#[cfg(target_os = "macos")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use gst_menubar_daemon::popup_manager::{PopupId, PopupManager};
    use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
    use winit::{
        application::ApplicationHandler,
        event::WindowEvent,
        event_loop::{ActiveEventLoop, EventLoop},
        platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS},
        window::WindowId,
    };
    #[derive(Default)]
    struct App {
        tray: Option<TrayIcon>,
        manager: PopupManager,
        open: Option<PopupId>,
    }
    impl ApplicationHandler<()> for App {
        fn resumed(&mut self, _: &ActiveEventLoop) {
            if self.tray.is_none() {
                self.tray = Some(
                    TrayIconBuilder::new()
                        .with_title("GST")
                        .with_tooltip("Gear Server Trace")
                        .build()
                        .expect("menu bar unavailable"),
                );
            }
        }
        fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}
        fn user_event(&mut self, _: &ActiveEventLoop, _: ()) {
            if let Some(id) = self.open.take().filter(|id| self.manager.is_running(*id)) {
                let _ = self.manager.close(id);
            } else {
                let path = std::env::current_exe()
                    .unwrap()
                    .with_file_name("gst-menubar-popup");
                match self.manager.spawn(&mut std::process::Command::new(path)) {
                    Ok(id) => self.open = Some(id),
                    Err(e) => {
                        let _ = notify_rust::Notification::new()
                            .summary("Gear Server Trace")
                            .body(&format!("Could not open popup: {e}"))
                            .show();
                    }
                }
            }
        }
    }
    let events = EventLoop::builder()
        .with_activation_policy(ActivationPolicy::Accessory)
        .build()?;
    let proxy = events.create_proxy();
    TrayIconEvent::set_event_handler(Some(move |event| {
        if matches!(
            event,
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            }
        ) {
            let _ = proxy.send_event(());
        }
    }));
    events.run_app(&mut App::default())?;
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("macOS required");
}
