use std::{
    fs, io,
    path::{Path, PathBuf},
};
const LABEL: &str = "com.cov4.gear-server-trace";
fn path(home: &Path) -> PathBuf {
    home.join("Library/LaunchAgents")
        .join(format!("{LABEL}.plist"))
}
pub fn enabled(home: &Path) -> bool {
    path(home).is_file()
}
fn plist(exe: &str) -> String {
    let escaped = exe
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>Label</key><string>{LABEL}</string>
<key>ProgramArguments</key><array><string>{escaped}</string></array>
<key>RunAtLoad</key><true/>
</dict></plist>
"#
    )
}
pub fn set(home: &Path, on: bool) -> io::Result<()> {
    let path = path(home);
    if on {
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(
            path,
            plist(
                std::env::current_exe()?
                    .to_str()
                    .ok_or(io::ErrorKind::InvalidData)?,
            ),
        )
    } else {
        match fs::remove_file(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn escapes_and_toggles() {
        assert!(plist("a&<>'\"").contains("a&amp;&lt;&gt;&apos;&quot;"));
        let home = std::env::temp_dir().join(format!("gst-home-{}", std::process::id()));
        fs::create_dir(&home).unwrap();
        set(&home, true).unwrap();
        assert!(enabled(&home));
        set(&home, false).unwrap();
        assert!(!enabled(&home));
        set(&home, false).unwrap();
        fs::remove_dir_all(home).unwrap();
    }
}
