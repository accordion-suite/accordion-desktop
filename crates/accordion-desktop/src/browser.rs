//! The browser away from home (decision 25 in the `accordion` repo's
//! `docs/decisions`).
//!
//! The app runs `accordion-sync`'s proxy, and points the computer's proxy
//! setup script setting at it while it has accounts, so the servers' names
//! work in any browser, at home or away: the signed-in Windows user's
//! setting, or on macOS every network service's, once the person allows it
//! with the Mac's password. A computer that already has a proxy or a
//! script of its own is left alone.

use std::sync::{Mutex, MutexGuard, PoisonError};

use accordion_sync::Client;
use accordion_sync::proxy::Proxy;
use serde::Serialize;

/// The argument the uninstaller runs the app with, to remove the setting.
pub const REMOVE_SETTING: &str = "--remove-browser-setting";

pub struct Browser {
    proxy: Option<Proxy>,
    /// What the window says about the browser, if anything.
    note: Mutex<Option<Note>>,
}

/// What the window says about the browser.
#[derive(Clone, Serialize)]
pub struct Note {
    pub text: String,
    /// Whether the window offers **Allow**, which asks for the Mac's
    /// password to change its proxy setting.
    pub allow: bool,
}

impl Note {
    fn plain(text: String) -> Self {
        Self { text, allow: false }
    }
}

/// Why the setting doesn't point at the proxy. Linux has no setting, and
/// only macOS's needs allowing.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub enum Problem {
    /// The computer has a proxy or a script of its own.
    LeftAlone,
    /// Changing the setting needs an admin's password, which the person
    /// hasn't given yet (macOS).
    NotAllowed,
}

impl Browser {
    /// Starts the proxy. If it can't start, syncing still works, and the
    /// window says why the browser doesn't.
    pub fn start() -> Self {
        // On macOS, the port the setting already names, so it needn't
        // change, which would need the Mac's password again.
        #[cfg(target_os = "macos")]
        let started = match setting::port() {
            Some(port) => Proxy::start_on(port).or_else(|_| Proxy::start()),
            None => Proxy::start(),
        };
        #[cfg(not(target_os = "macos"))]
        let started = Proxy::start();
        match started {
            Ok(proxy) => Self {
                proxy: Some(proxy),
                note: Mutex::new(None),
            },
            Err(err) => Self {
                proxy: None,
                note: Mutex::new(Some(Note::plain(format!(
                    "Away from home, your browser can't reach Accordion through this app, because \
                     its proxy couldn't start ({err}). Files still sync."
                )))),
            },
        }
    }

    fn note_mut(&self) -> MutexGuard<'_, Option<Note>> {
        self.note.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn note(&self) -> Option<Note> {
        self.note_mut().clone()
    }

    /// Whether the setting points at the proxy, or can't because the
    /// computer has its own, so asking to allow it would do nothing.
    pub fn allowed(&self) -> bool {
        !self.note_mut().as_ref().is_some_and(|note| note.allow)
    }

    /// On macOS, asks for the Mac's password through macOS's own dialog,
    /// and points the setting at the proxy. Closing the dialog changes
    /// nothing, and the window still offers **Allow**. Elsewhere, the
    /// setting needs no password, so there's nothing to allow.
    pub fn allow(&self) -> Result<(), String> {
        let Some(proxy) = &self.proxy else {
            return Ok(());
        };
        let allowed = setting::allow(proxy);
        self.update();
        allowed
    }

    /// Lists an account's server for the browser while the account starts.
    pub fn expect(&self, account: &str, server: &str) {
        if let Some(proxy) = &self.proxy {
            proxy.expect(account, server);
        }
        self.update();
    }

    /// Carries the browser's connections to an account's server through
    /// the account's own client.
    pub fn serve(&self, account: &str, client: Client) {
        if let Some(proxy) = &self.proxy {
            proxy.serve(account, client);
        }
        self.update();
    }

    pub fn forget(&self, account: &str) {
        if let Some(proxy) = &self.proxy {
            proxy.forget(account);
        }
        self.update();
    }

    /// Points the setting at the proxy while it has servers, and removes it
    /// once it has none.
    fn update(&self) {
        let Some(proxy) = &self.proxy else {
            return;
        };
        if !proxy.has_servers() {
            setting::remove();
            *self.note_mut() = None;
            return;
        }
        *self.note_mut() = match setting::point_at(proxy) {
            Ok(()) => None,
            Err(Problem::LeftAlone) => Some(Note::plain(
                "This computer already has a proxy setting, so Accordion left it as it is. Away \
                 from home, your browser needs the WireGuard app to reach Accordion. Your files \
                 sync either way."
                    .into(),
            )),
            Err(Problem::NotAllowed) => Some(Note {
                text: "To open Accordion in your browser away from home, allow Accordion to \
                       change this Mac's proxy setting. macOS asks for your password once."
                    .into(),
                allow: true,
            }),
        };
    }

    /// Removes the setting, as when the app quits.
    pub fn stop(&self) {
        setting::remove();
    }
}

#[cfg(windows)]
pub mod setting {
    //! The proxy setup script setting in the signed-in user's Internet
    //! Settings, which Edge, Chrome, and Firefox (by default) follow. It
    //! needs no admin rights.

    use windows::Win32::Networking::WinInet::{
        INTERNET_OPTION_REFRESH, INTERNET_OPTION_SETTINGS_CHANGED, InternetSetOptionW,
    };
    use windows::Win32::System::Registry::{
        HKEY_CURRENT_USER, REG_SZ, REG_VALUE_TYPE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
        RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
    };
    use windows::core::HSTRING;

    use super::Problem;
    use accordion_sync::proxy::Proxy;

    const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";
    const SCRIPT: &str = "AutoConfigURL";

    /// Whether a script address is the app's own, including one left from
    /// a run that didn't quit normally.
    fn ours(url: &str) -> bool {
        url.starts_with("http://127.0.0.1:") && url.contains(accordion_sync::proxy::SCRIPT_PATH)
    }

    fn read_text(name: &str) -> Option<String> {
        let key = HSTRING::from(KEY);
        let name = HSTRING::from(name);
        let mut size = 0u32;
        unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                &key,
                &name,
                RRF_RT_REG_SZ,
                None,
                None,
                Some(&mut size),
            )
            .ok()
            .ok()?;
            let mut buffer = vec![0u16; (size as usize).div_ceil(2)];
            RegGetValueW(
                HKEY_CURRENT_USER,
                &key,
                &name,
                RRF_RT_REG_SZ,
                None,
                Some(buffer.as_mut_ptr().cast()),
                Some(&mut size),
            )
            .ok()
            .ok()?;
            let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
            Some(String::from_utf16_lossy(&buffer[..end]))
        }
    }

    fn read_number(name: &str) -> Option<u32> {
        let mut value = 0u32;
        let mut size = 4u32;
        let mut kind = REG_VALUE_TYPE::default();
        unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                &HSTRING::from(KEY),
                &HSTRING::from(name),
                RRF_RT_REG_DWORD,
                Some(&mut kind),
                Some((&raw mut value).cast()),
                Some(&mut size),
            )
            .ok()
            .ok()?;
        }
        Some(value)
    }

    /// Tells Windows and the browsers that the setting changed, so they
    /// read the script again.
    fn announce() {
        unsafe {
            let _ = InternetSetOptionW(None, INTERNET_OPTION_SETTINGS_CHANGED, None, 0);
            let _ = InternetSetOptionW(None, INTERNET_OPTION_REFRESH, None, 0);
        }
    }

    pub fn point_at(proxy: &Proxy) -> Result<(), Problem> {
        let url = proxy.script_url();
        let current = read_text(SCRIPT).filter(|current| !current.is_empty());
        if current.as_deref().is_some_and(|current| !ours(current))
            || read_number("ProxyEnable").unwrap_or(0) != 0
        {
            return Err(Problem::LeftAlone);
        }
        if current.as_deref() == Some(url.as_str()) {
            return Ok(());
        }
        let value: Vec<u16> = url.encode_utf16().chain([0]).collect();
        unsafe {
            let _ = RegSetKeyValueW(
                HKEY_CURRENT_USER,
                &HSTRING::from(KEY),
                &HSTRING::from(SCRIPT),
                REG_SZ.0,
                Some(value.as_ptr().cast()),
                (value.len() * 2) as u32,
            );
        }
        announce();
        Ok(())
    }

    /// The setting needs no password on Windows.
    pub fn allow(_proxy: &Proxy) -> Result<(), String> {
        Ok(())
    }

    /// Removes the setting if it's the app's.
    pub fn remove() {
        if !read_text(SCRIPT).is_some_and(|current| ours(&current)) {
            return;
        }
        unsafe {
            let _ = RegDeleteKeyValueW(
                HKEY_CURRENT_USER,
                &HSTRING::from(KEY),
                &HSTRING::from(SCRIPT),
            );
        }
        announce();
    }
}

#[cfg(target_os = "macos")]
pub mod setting {
    //! macOS keeps a proxy setting for each network service, such as Wi-Fi
    //! and Ethernet, which Safari, Chrome, and Firefox (by default) follow,
    //! and only an admin can change it. The app asks once, through macOS's
    //! own password dialog, and points every enabled service's automatic
    //! proxy setting at a script address that stays the same, so it never
    //! needs to ask again. The setting stays when the app quits: browsers
    //! then find nothing at the address and go direct.

    use std::process::Command;

    use accordion_sync::proxy::Proxy;

    use super::Problem;
    use super::mac::{self, NETWORKSETUP, Service, Status};

    fn run(args: &[&str]) -> Option<String> {
        let output = Command::new(NETWORKSETUP).args(args).output().ok()?;
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
    }

    /// Each enabled network service, with its settings.
    pub(crate) fn services() -> Vec<Service> {
        let Some(list) = run(&["-listallnetworkservices"]) else {
            return Vec::new();
        };
        mac::service_names(&list)
            .into_iter()
            .map(|name| Service {
                script: run(&["-getautoproxyurl", &name])
                    .and_then(|output| mac::script_of(&output)),
                proxy: ["-getwebproxy", "-getsecurewebproxy"]
                    .iter()
                    .any(|ask| run(&[ask, &name]).is_some_and(|output| mac::enabled(&output))),
                name,
            })
            .collect()
    }

    /// The port the setting already names, if any.
    pub fn port() -> Option<u16> {
        mac::status(&services()).port()
    }

    pub fn point_at(proxy: &Proxy) -> Result<(), Problem> {
        match mac::status(&services()) {
            Status::Ours(port) if port == proxy.port() => Ok(()),
            Status::Other => Err(Problem::LeftAlone),
            _ => Err(Problem::NotAllowed),
        }
    }

    pub fn allow(proxy: &Proxy) -> Result<(), String> {
        let url = mac::script_url(proxy.port());
        let services = services();
        if mac::status(&services) == Status::Other {
            return Ok(());
        }
        let names: Vec<&str> = services
            .iter()
            .filter(|service| service.script.as_deref() != Some(url.as_str()))
            .map(|service| service.name.as_str())
            .collect();
        if names.is_empty() {
            return Ok(());
        }
        let output = Command::new("/usr/bin/osascript")
            .arg("-e")
            .arg(mac::admin_script(&mac::set_command(&names, &url)))
            .output()
            .map_err(|err| format!("Accordion couldn't ask for your password ({err})."))?;
        if output.status.success() {
            return Ok(());
        }
        let error = String::from_utf8_lossy(&output.stderr);
        // Closing the dialog or selecting Cancel.
        if error.contains("(-128)") {
            return Ok(());
        }
        Err(format!(
            "Accordion couldn't change this Mac's proxy setting ({}).",
            error.trim()
        ))
    }

    /// The setting stays, since changing it needs the Mac's password.
    pub fn remove() {}
}

#[cfg(not(any(windows, target_os = "macos")))]
pub mod setting {
    //! Linux desktops leave the browser to the WireGuard app (decision 25).

    use accordion_sync::proxy::Proxy;

    use super::Problem;

    pub fn point_at(_proxy: &Proxy) -> Result<(), Problem> {
        Ok(())
    }

    pub fn allow(_proxy: &Proxy) -> Result<(), String> {
        Ok(())
    }

    pub fn remove() {}
}

/// Reading macOS's `networksetup` and writing the command that changes the
/// setting, apart from running them, so they're tested everywhere.
#[cfg(any(target_os = "macos", test))]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod mac {
    use accordion_sync::proxy::SCRIPT_PATH;

    pub const NETWORKSETUP: &str = "/usr/sbin/networksetup";

    /// What macOS's password dialog says.
    const PROMPT: &str = "Accordion wants to change this Mac's proxy setting, so your browser \
                          can reach Accordion away from home.";

    /// A network service, such as Wi-Fi, and its settings.
    #[derive(Debug)]
    pub struct Service {
        pub name: String,
        /// Its automatic proxy script's address, while that's turned on.
        pub script: Option<String>,
        /// Whether it has a web proxy of its own turned on.
        pub proxy: bool,
    }

    #[derive(Debug, PartialEq, Eq)]
    pub enum Status {
        /// Every enabled service uses the app's script, at this port.
        Ours(u16),
        /// A service has a proxy or a script of its own.
        Other,
        /// Not every service uses the app's script yet, such as a new
        /// network adapter. The port is one that some service names.
        Missing(Option<u16>),
    }

    impl Status {
        pub fn port(&self) -> Option<u16> {
            match self {
                Self::Ours(port) | Self::Missing(Some(port)) => Some(*port),
                _ => None,
            }
        }
    }

    /// The script's address. Unlike on Windows, it carries no version,
    /// since changing it needs the Mac's password.
    pub fn script_url(port: u16) -> String {
        format!("http://127.0.0.1:{port}{SCRIPT_PATH}")
    }

    /// The port of the app's script address, or `None` for another one.
    fn our_port(url: &str) -> Option<u16> {
        let rest = url.strip_prefix("http://127.0.0.1:")?;
        let at = rest.find('/')?;
        let (port, path) = rest.split_at(at);
        path.starts_with(SCRIPT_PATH)
            .then(|| port.parse().ok())
            .flatten()
    }

    /// The enabled services in `networksetup -listallnetworkservices`,
    /// which starts with a line about the asterisks that mark disabled ones.
    pub fn service_names(list: &str) -> Vec<String> {
        list.lines()
            .skip(1)
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('*'))
            .map(str::to_owned)
            .collect()
    }

    /// The script in `networksetup -getautoproxyurl`, if it's turned on.
    pub fn script_of(output: &str) -> Option<String> {
        let url = output
            .lines()
            .find_map(|line| line.trim().strip_prefix("URL:"))?
            .trim();
        (enabled(output) && !url.is_empty() && url != "(null)").then(|| url.to_owned())
    }

    /// Whether `networksetup -getwebproxy` or the like says it's turned on.
    pub fn enabled(output: &str) -> bool {
        output.lines().any(|line| line.trim() == "Enabled: Yes")
    }

    pub fn status(services: &[Service]) -> Status {
        let mut ports = Vec::new();
        for service in services {
            if service.proxy {
                return Status::Other;
            }
            if let Some(script) = &service.script {
                match our_port(script) {
                    Some(port) => ports.push(port),
                    None => return Status::Other,
                }
            }
        }
        match ports.first() {
            Some(&first) if ports.len() == services.len() && ports.iter().all(|&p| p == first) => {
                Status::Ours(first)
            }
            first => Status::Missing(first.copied()),
        }
    }

    /// The shell command that points the services named at `url`, which
    /// also turns their automatic proxy setting on.
    pub fn set_command(names: &[&str], url: &str) -> String {
        names
            .iter()
            .map(|name| {
                format!(
                    "{NETWORKSETUP} -setautoproxyurl {} {}",
                    shell_quoted(name),
                    shell_quoted(url)
                )
            })
            .collect::<Vec<_>>()
            .join(" && ")
    }

    /// The AppleScript that runs `command` as an admin, after macOS's
    /// password dialog.
    pub fn admin_script(command: &str) -> String {
        format!(
            "do shell script \"{}\" with prompt \"{}\" with administrator privileges",
            applescript_quoted(command),
            applescript_quoted(PROMPT)
        )
    }

    fn shell_quoted(text: &str) -> String {
        format!("'{}'", text.replace('\'', r"'\''"))
    }

    fn applescript_quoted(text: &str) -> String {
        text.replace('\\', r"\\").replace('"', r#"\""#)
    }
}

#[cfg(test)]
mod tests {
    use super::mac::*;

    fn service(name: &str, script: Option<&str>, proxy: bool) -> Service {
        Service {
            name: name.into(),
            script: script.map(str::to_owned),
            proxy,
        }
    }

    #[test]
    fn reads_networksetup() {
        let list = "An asterisk (*) denotes that a network service is disabled.\n\
                    Ethernet\nWi-Fi\n*Thunderbolt Bridge\niPhone USB\n";
        assert_eq!(service_names(list), ["Ethernet", "Wi-Fi", "iPhone USB"]);
        assert_eq!(script_of("URL: (null)\nEnabled: No\n"), None);
        assert_eq!(
            script_of("URL: http://127.0.0.1:4567/accordion.pac\nEnabled: No\n"),
            None
        );
        assert_eq!(
            script_of("URL: http://127.0.0.1:4567/accordion.pac\nEnabled: Yes\n").as_deref(),
            Some("http://127.0.0.1:4567/accordion.pac")
        );
        assert!(!enabled(
            "Enabled: No\nServer: \nPort: 0\nAuthenticated Proxy Enabled: 0\n"
        ));
        assert!(enabled(
            "Enabled: Yes\nServer: proxy.example\nPort: 8080\nAuthenticated Proxy Enabled: 0\n"
        ));
    }

    #[test]
    fn knows_whose_setting_it_is() {
        let ours = script_url(4567);
        assert_eq!(ours, "http://127.0.0.1:4567/accordion.pac");
        let both = [
            service("Wi-Fi", Some(&ours), false),
            service("Ethernet", Some(&ours), false),
        ];
        assert_eq!(status(&both), Status::Ours(4567));
        // A new adapter, and a Mac that hasn't allowed it yet.
        let one = [
            service("Wi-Fi", Some(&ours), false),
            service("USB LAN", None, false),
        ];
        assert_eq!(status(&one), Status::Missing(Some(4567)));
        assert_eq!(
            status(&[service("Wi-Fi", None, false)]),
            Status::Missing(None)
        );
        // Someone else's script or proxy is left alone.
        let other = [service(
            "Wi-Fi",
            Some("http://wpad.example/proxy.pac"),
            false,
        )];
        assert_eq!(status(&other), Status::Other);
        assert_eq!(status(&[service("Wi-Fi", None, true)]), Status::Other);
        let lookalike = [service(
            "Wi-Fi",
            Some("http://127.0.0.1:4567/other.pac"),
            false,
        )];
        assert_eq!(status(&lookalike), Status::Other);
    }

    #[test]
    fn quotes_service_names_for_the_shell_and_applescript() {
        let command = set_command(&["Wi-Fi", r#"Sam's "Dock""#], &script_url(4567));
        assert_eq!(
            command,
            r#"/usr/sbin/networksetup -setautoproxyurl 'Wi-Fi' 'http://127.0.0.1:4567/accordion.pac' && /usr/sbin/networksetup -setautoproxyurl 'Sam'\''s "Dock"' 'http://127.0.0.1:4567/accordion.pac'"#
        );
        let script = admin_script(&command);
        assert!(script.starts_with(r#"do shell script "/usr/sbin/networksetup"#));
        assert!(script.contains(r#"'Sam'\\''s \"Dock\"'"#), "{script}");
        assert!(script.ends_with("with administrator privileges"));
    }

    /// On GitHub's Macs, which run sudo without a password, the command
    /// really changes the setting, and the app reads it back as its own.
    #[cfg(target_os = "macos")]
    #[test]
    fn points_every_service_at_the_app_on_a_mac() {
        use std::process::Command;
        let ci = std::env::var_os("CI").is_some();
        let sudo = Command::new("sudo")
            .args(["-n", "true"])
            .status()
            .is_ok_and(|status| status.success());
        if !ci || !sudo {
            return;
        }
        let services = super::setting::services();
        assert!(!services.is_empty(), "this Mac has no network services");
        let names: Vec<&str> = services
            .iter()
            .map(|service| service.name.as_str())
            .collect();
        let url = script_url(4567);
        let done = Command::new("sudo")
            .args(["-n", "/bin/sh", "-c", &set_command(&names, &url)])
            .status()
            .unwrap();
        assert!(done.success());
        assert_eq!(status(&super::setting::services()), Status::Ours(4567));
        assert_eq!(super::setting::port(), Some(4567));
        // Turn it off again on the runner.
        for name in names {
            let _ = Command::new("sudo")
                .args(["-n", NETWORKSETUP, "-setautoproxystate", name, "off"])
                .status();
        }
    }
}
