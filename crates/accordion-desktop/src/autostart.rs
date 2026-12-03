//! Starting the app when you sign in to the computer, so files keep
//! syncing. It's turned on when the first account is added.

/// The argument the app starts with at sign-in, so it stays in the tray
/// instead of opening its window.
pub const BACKGROUND: &str = "--background";

#[cfg(windows)]
pub fn turn_on() {
    // A build being tried keeps its settings apart, and shouldn't start at
    // sign-in.
    if std::env::var_os("ACCORDION_DESKTOP_HOME").is_some() {
        return;
    }
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegSetKeyValueW};
    use windows::core::HSTRING;

    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let command = format!("\"{}\" {BACKGROUND}", exe.display());
    let value: Vec<u16> = command.encode_utf16().chain([0]).collect();
    unsafe {
        let _ = RegSetKeyValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(r"Software\Microsoft\Windows\CurrentVersion\Run"),
            &HSTRING::from("Accordion"),
            REG_SZ.0,
            Some(value.as_ptr().cast()),
            (value.len() * 2) as u32,
        );
    }
}

/// A launch agent in `~/Library/LaunchAgents`, which macOS runs when the
/// person signs in. macOS shows a notice that Accordion added a background
/// item, and lists it in **System Settings** > **General** > **Login
/// Items**, where it can be turned off.
#[cfg(target_os = "macos")]
pub fn turn_on() {
    if std::env::var_os("ACCORDION_DESKTOP_HOME").is_some() {
        return;
    }
    let (Ok(exe), Some(home)) = (std::env::current_exe(), std::env::var_os("HOME")) else {
        return;
    };
    let Some(exe) = exe.to_str() else {
        return;
    };
    // Opened from the disk image, or from Downloads before it was moved,
    // the app runs from a place that's gone by the next sign-in.
    if exe.starts_with("/Volumes/") || exe.contains("/AppTranslocation/") {
        return;
    }
    let path = std::path::Path::new(&home).join(format!("Library/LaunchAgents/{LABEL}.plist"));
    let _ = std::fs::create_dir_all(path.parent().expect("it's in a folder"));
    let _ = std::fs::write(&path, launch_agent(exe));
}

#[cfg(any(target_os = "macos", test))]
const LABEL: &str = "io.github.accordion-suite.desktop";

#[cfg(any(target_os = "macos", test))]
fn launch_agent(exe: &str) -> String {
    let exe = exe
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{exe}</string>
    <string>{BACKGROUND}</string>
  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>ProcessType</key>
  <string>Interactive</string>
</dict>
</plist>
"#
    )
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn turn_on() {}

#[cfg(test)]
mod tests {
    #[test]
    fn the_launch_agent_starts_the_app_in_the_background() {
        let plist = super::launch_agent("/Applications/A & B.app/Contents/MacOS/Accordion");
        assert!(
            plist.contains("<string>/Applications/A &amp; B.app/Contents/MacOS/Accordion</string>")
        );
        assert!(plist.contains("<string>--background</string>"));
        assert!(plist.contains("<string>io.github.accordion-suite.desktop</string>"));
    }
}
