use std::{
    io,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::Duration,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PopupId {
    pub generation: u64,
    pub pid: u32,
}

struct Popup {
    id: PopupId,
    child: Arc<Mutex<Child>>,
    input: Option<mpsc::SyncSender<()>>,
    latest: Arc<Mutex<Option<muninn_protocol::MetricSnapshot>>>,
    grace: Duration,
}

fn reap(child: &Mutex<Child>) {
    let mut child = child.lock().unwrap();
    if !matches!(child.try_wait(), Ok(Some(_))) {
        let _ = child.kill();
        let _ = child.wait();
    }
}
impl Drop for Popup {
    fn drop(&mut self) {
        reap(&self.child)
    }
}

#[derive(Default)]
pub struct PopupManager {
    generation: u64,
    current: Option<Popup>,
}
impl PopupManager {
    pub fn spawn(&mut self, cmd: &mut Command) -> io::Result<PopupId> {
        self.start(cmd, Duration::from_secs(1))
    }
    fn start(&mut self, cmd: &mut Command, grace: Duration) -> io::Result<PopupId> {
        let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
        self.generation += 1;
        let id = PopupId {
            generation: self.generation,
            pid: child.id(),
        };
        let mut input = child.stdin.take().unwrap();
        let (tx, rx) = mpsc::sync_channel(1);
        let latest = Arc::new(Mutex::new(None));
        let mut output = child.stdout.take().unwrap();
        let child = Arc::new(Mutex::new(child));
        let popup = Popup {
            id,
            child: child.clone(),
            input: Some(tx),
            latest: latest.clone(),
            grace,
        };
        // Never block the tray on a slow pipe. Only the newest pending sample matters.
        thread::Builder::new().spawn(move || {
            while rx.recv().is_ok() {
                let snapshot = latest.lock().unwrap().take();
                if let Some(s) = snapshot
                    && muninn_protocol::framing::write_snapshot(&mut input, s).is_err()
                {
                    break;
                }
            }
        })?;
        // Keep the watchdog tied to this child even if a later popup reuses its PID.
        thread::Builder::new().spawn(move || {
            let _ = io::copy(&mut output, &mut io::sink());
            thread::sleep(grace);
            reap(&child);
        })?;
        self.current = Some(popup);
        Ok(id)
    }
    pub fn is_running(&self, id: PopupId) -> bool {
        self.current
            .as_ref()
            .is_some_and(|p| p.id == id && matches!(p.child.lock().unwrap().try_wait(), Ok(None)))
    }
    pub fn send(&self, id: PopupId, snapshot: muninn_protocol::MetricSnapshot) -> io::Result<()> {
        if let Some(p) = self.current.as_ref().filter(|p| p.id == id)
            && let Some(tx) = &p.input
        {
            *p.latest.lock().unwrap() = Some(snapshot);
            if let Err(mpsc::TrySendError::Disconnected(_)) = tx.try_send(()) {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
        }
        Ok(())
    }
    pub fn close(&mut self, id: PopupId) -> io::Result<()> {
        if let Some(p) = self.current.as_mut().filter(|p| p.id == id)
            && p.input.take().is_some()
            && p.child.lock().unwrap().try_wait()?.is_none()
        {
            let child = p.child.clone();
            let grace = p.grace;
            thread::Builder::new().spawn(move || {
                thread::sleep(grace);
                reap(&child);
            })?;
        }
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    #[test]
    fn eof_reaps_live_child() {
        let mut manager = PopupManager::default();
        manager
            .start(
                Command::new("sh").args(["-c", "exec 1>&-; exec sleep 10"]),
                Duration::from_millis(20),
            )
            .unwrap();
        let child = &manager.current.as_ref().unwrap().child;
        for _ in 0..100 {
            if let Some(status) = child.lock().unwrap().try_wait().unwrap() {
                assert!(!status.success());
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("child still alive after stdout EOF")
    }
    #[test]
    fn snapshot_reaches_child_and_close_signals_eof() {
        let mut manager = PopupManager::default();
        let id=manager.spawn(Command::new("sh").args(["-c",r#"read -r line && case "$line" in *MetricSnapshot*) ! read -r extra;; *) exit 1;; esac"#])).unwrap();
        manager.send(id, Default::default()).unwrap();
        manager.close(id).unwrap();
        for _ in 0..100 {
            if let Some(status) = manager
                .current
                .as_ref()
                .unwrap()
                .child
                .lock()
                .unwrap()
                .try_wait()
                .unwrap()
            {
                assert!(status.success());
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("popup did not receive EOF")
    }
    #[test]
    fn close_after_exit_is_idempotent() {
        let mut manager = PopupManager::default();
        let id = manager.spawn(&mut Command::new("true")).unwrap();
        let child = manager.current.as_ref().unwrap().child.clone();
        child.lock().unwrap().wait().unwrap();
        assert!(!manager.is_running(id));
        manager.close(id).unwrap();
        manager.close(id).unwrap();
        assert!(manager.current.as_ref().unwrap().input.is_none());
    }

    #[test]
    fn stale_events_and_drop() {
        let mut manager = PopupManager::default();
        let id = manager.spawn(Command::new("sleep").arg("10")).unwrap();
        manager
            .close(PopupId {
                generation: 0,
                ..id
            })
            .unwrap();
        manager.close(PopupId { pid: 0, ..id }).unwrap();
        assert!(manager.current.as_ref().unwrap().input.is_some());
        let child = manager.current.as_ref().unwrap().child.clone();
        drop(manager);
        assert!(child.lock().unwrap().try_wait().unwrap().is_some());
    }
}
