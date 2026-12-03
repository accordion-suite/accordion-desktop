//! The browser away from home (decision 25 in the `accordion` repo's
//! `docs/decisions`).
//!
//! The app runs `accordion-sync`'s proxy, and points the signed-in Windows
//! user's proxy setup script setting at it while it has accounts, so the
//! servers' names work in any browser, at home or away. A computer that
//! already has a proxy or a script of its own is left alone.

use std::sync::{Mutex, MutexGuard, PoisonError};

use accordion_sync::Client;
use accordion_sync::proxy::Proxy;

/// The argument the uninstaller runs the app with, to remove the setting.
pub const REMOVE_SETTING: &str = "--remove-browser-setting";

pub struct Browser {
    proxy: Option<Proxy>,
    /// What the window says about the browser, if anything.
    note: Mutex<Option<String>>,
}

impl Browser {
    /// Starts the proxy. If it can't start, syncing still works, and the
    /// window says why the browser doesn't.
    pub fn start() -> Self {
        match Proxy::start() {
            Ok(proxy) => Self {
                proxy: Some(proxy),
                note: Mutex::new(None),
            },
            Err(err) => Self {
                proxy: None,
                note: Mutex::new(Some(format!(
                    "Away from home, your browser can't reach Accordion through this app, because \
                     its proxy couldn't start ({err}). Files still sync."
                ))),
            },
        }
    }

    fn note_mut(&self) -> MutexGuard<'_, Option<String>> {
        self.note.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn note(&self) -> Option<String> {
        self.note_mut().clone()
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
        *self.note_mut() = match setting::point_at(&proxy.script_url()) {
            Ok(()) => None,
            Err(setting::LeftAlone) => Some(
                "This computer already has a proxy setting, so Accordion left it as it is. Away \
                 from home, your browser needs the WireGuard app to reach Accordion. Your files \
                 sync either way."
                    .into(),
            ),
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

    const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";
    const SCRIPT: &str = "AutoConfigURL";

    /// The computer has a proxy or a script that isn't the app's.
    pub struct LeftAlone;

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

    pub fn point_at(url: &str) -> Result<(), LeftAlone> {
        let current = read_text(SCRIPT).filter(|current| !current.is_empty());
        if current.as_deref().is_some_and(|current| !ours(current))
            || read_number("ProxyEnable").unwrap_or(0) != 0
        {
            return Err(LeftAlone);
        }
        if current.as_deref() == Some(url) {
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

#[cfg(not(windows))]
pub mod setting {
    //! macOS keeps proxy settings per network, and changing them needs an
    //! admin's password, so its browser setting waits for a look of its own
    //! (decision 23's macOS plan). Linux desktops leave the browser to the
    //! WireGuard app (decision 25).

    pub struct LeftAlone;

    pub fn point_at(_url: &str) -> Result<(), LeftAlone> {
        Ok(())
    }

    pub fn remove() {}
}
