use std::{fs::File, io, os::unix::fs::OpenOptionsExt, path::Path};
pub fn acquire(path: &Path) -> io::Result<File> {
    let file = File::options()
        .create(true)
        .write(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    // File::try_lock uses LOCK_EX | LOCK_NB on macOS.
    file.try_lock()?;
    Ok(file)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn released_on_drop() {
        let path = std::env::temp_dir().join(format!("muninn-{}.lock", std::process::id()));
        let guard = acquire(&path).unwrap();
        assert!(acquire(&path).is_err());
        drop(guard);
        // Parallel subprocess tests may briefly hold a forked fd until exec closes O_CLOEXEC.
        let mut locked = acquire(&path);
        for _ in 0..10 {
            if locked.is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
            locked = acquire(&path);
        }
        locked.unwrap();
        std::fs::remove_file(path).unwrap();
    }
}
