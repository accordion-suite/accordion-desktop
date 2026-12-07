//! The Accordion desktop app (decision 23 in the `accordion` repo's
//! `docs/decisions`). It lives in the system tray or the menu bar, and
//! keeps each account's Drive in sync. On Windows, each account is in File
//! Explorer's navigation pane, and files download when you open them. On
//! macOS, each account is a folder kept in full, until the app moves to
//! File Provider.

// No console window on Windows.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod accounts;
mod apps;
mod autostart;
mod browser;
#[cfg(windows)]
mod files;
mod syncing;
mod tray;

use std::sync::Arc;

use accordion_sync::Reach;
use accordion_sync::add::{BrowserSetup, add as add_with_code};
use accordion_sync::oauth::{DESKTOP_CLIENT_ID, Pending};
use tauri::{AppHandle, Manager, RunEvent, State, WebviewUrl, WebviewWindowBuilder};

use crate::syncing::{AccountView, App};

fn main() {
    // The uninstaller removes the browser's proxy setting this way.
    if std::env::args().any(|arg| arg == browser::REMOVE_SETTING) {
        browser::setting::remove();
        return;
    }
    let background = std::env::args().any(|arg| arg == autostart::BACKGROUND);
    tauri::Builder::default()
        // Starting the app again, such as from the Start menu, opens the
        // window of the one that's running.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_window(app);
        }))
        .setup(move |app| {
            // A menu bar app, with no Dock icon or menu bar of its own.
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            let state = App::new(app.handle().clone()).map_err(std::io::Error::other)?;
            app.manage(Arc::clone(&state));
            tray::create(app.handle(), &state.views())?;
            state.start_all();
            if !background || state.accounts().is_empty() {
                show_window(app.handle());
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            list,
            sign_in,
            cancel_sign_in,
            use_code,
            use_setup,
            remove,
            rename,
            open_folder,
            open_in_browser,
            open_app,
            browser_note,
            allow_browser,
            sync_now,
            dismiss_notices,
            allow_deletes,
            bring_back,
            suggested_name,
            version,
        ])
        .build(tauri::generate_context!())
        .expect("the app starts")
        .run(|app, event| match event {
            // Closing the window leaves the app syncing in the tray. Only
            // **Quit Accordion** ends it.
            RunEvent::ExitRequested {
                api, code: None, ..
            } => api.prevent_exit(),
            // A browser left open then reaches the server directly, as the
            // script said to when the proxy is gone, until the app starts
            // again.
            RunEvent::Exit => {
                if let Some(state) = app.try_state::<Arc<App>>() {
                    state.browser.stop();
                }
            }
            // Opening the app again on macOS, such as from Applications,
            // reaches the one that's running instead of starting another.
            #[cfg(target_os = "macos")]
            RunEvent::Reopen { .. } => show_window(app),
            _ => {}
        });
}

/// Opens the app's window, or brings it to the front.
pub fn show_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        return;
    }
    let _ = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        .title("Accordion")
        .inner_size(520.0, 660.0)
        .min_inner_size(400.0, 480.0)
        .center()
        .build();
}

/// Opens an account's folder in File Explorer or Finder.
pub fn open_folder_of(app: &AppHandle, id: &str) {
    let state = app.state::<Arc<App>>();
    if let Some(account) = state.account(id) {
        open(account.folder.as_os_str());
    }
}

/// Opens an account's server in the default browser.
pub fn open_in_browser_of(app: &AppHandle, id: &str) {
    let state = app.state::<Arc<App>>();
    if let Some(account) = state.account(id) {
        open(std::ffi::OsStr::new(&format!("{}/", account.server)));
    }
}

/// Opens one of an account's apps, such as Docs, in the default browser.
pub fn open_app_of(app: &AppHandle, id: &str, web_app: &str) {
    let state = app.state::<Arc<App>>();
    if let (Some(account), Some(web_app)) = (state.account(id), apps::find(web_app)) {
        open(std::ffi::OsStr::new(&format!(
            "{}{}",
            account.server, web_app.home
        )));
    }
}

/// Opens a folder in File Explorer, or an address in the default browser.
/// `explorer.exe` mistakes a long address with `&` in it for a folder and
/// opens Documents, so Windows' shell opens both instead.
#[cfg(windows)]
fn open(target: &std::ffi::OsStr) {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::{HSTRING, PCWSTR, w};

    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &HSTRING::from(target),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

#[cfg(not(windows))]
fn open(target: &std::ffi::OsStr) {
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(not(target_os = "macos"))]
    let program = "xdg-open";
    let _ = std::process::Command::new(program).arg(target).spawn();
}

#[tauri::command]
fn list(state: State<'_, Arc<App>>) -> Vec<AccountView> {
    state.views()
}

/// The name the add form suggests: "Home" for the first account.
/// The app's version, which a release's tag must match.
#[tauri::command]
fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[tauri::command]
fn suggested_name(state: State<'_, Arc<App>>) -> String {
    if state.accounts().is_empty() {
        "Home".into()
    } else {
        String::new()
    }
}

fn check_name(state: &App, name: &str) -> Result<(), String> {
    check_name_except(state, name, None)
}

/// Checks a name, leaving out the account `except`, which is being renamed.
fn check_name_except(state: &App, name: &str, except: Option<&str>) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Enter a name for this account, such as Home or Work.".into());
    }
    if name.contains(['<', '>', ':', '"', '/', '\\', '|', '?', '*']) {
        return Err("A name can't have any of these: < > : \" / \\ | ? *".into());
    }
    if state.accounts().iter().any(|account| {
        Some(account.id.as_str()) != except && account.name.eq_ignore_ascii_case(name)
    }) {
        return Err(format!(
            "There's already an account named {name}. Choose another name."
        ));
    }
    Ok(())
}

/// Adds an account by signing in through the browser: Accordion's sign-in
/// page opens, and the person allows this computer there.
#[tauri::command]
async fn sign_in(
    state: State<'_, Arc<App>>,
    server: String,
    name: String,
) -> Result<AccountView, String> {
    check_name(&state, &name)?;
    let device = accounts::device_name();
    let server = with_scheme(&server);
    let pending = Pending::start_as(DESKTOP_CLIENT_ID, &server, &device, Reach::default())
        .await
        .map_err(|err| err.to_string())?;
    open(std::ffi::OsStr::new(&pending.url));
    let added = tokio::select! {
        added = pending.finish() => added.map_err(|err| err.to_string())?,
        () = state.cancel_sign_in.notified() => {
            return Err("Signing in was canceled.".into());
        }
    };
    state.add(&name, device, added)
}

#[tauri::command]
fn cancel_sign_in(state: State<'_, Arc<App>>) {
    state.cancel_sign_in.notify_waiters();
}

/// Adds an account with a code from Accordion's Settings, or its whole
/// setup, such as away from home.
#[tauri::command]
async fn use_code(
    state: State<'_, Arc<App>>,
    server: String,
    code: String,
    name: String,
) -> Result<AccountView, String> {
    check_name(&state, &name)?;
    let device = accounts::device_name();
    let server = server.trim();
    let server = (!server.is_empty()).then(|| with_scheme(server));
    let added = add_with_code(code.trim(), server.as_deref(), &device, Reach::default())
        .await
        .map_err(|err| err.to_string())?;
    state.add(&name, device, added)
}

/// What the proxy calls a setup's sign-in while it lasts.
const SETTING_UP: &str = "setting-up";

/// Adds an account with a setup an admin made for this computer (decision
/// 25 in the `accordion` repo's `docs/decisions`). The browser opens at the
/// sign-in page, or the welcome page for someone new, through the app's
/// proxy and the setup's temporary tunnel, so it works from another home.
/// The person signs in there as themselves, and allows this computer.
#[tauri::command]
async fn use_setup(
    state: State<'_, Arc<App>>,
    server: String,
    code: String,
    name: String,
) -> Result<AccountView, String> {
    check_name(&state, &name)?;
    let Some(setup) = BrowserSetup::parse(&code) else {
        return Err("That setup isn't complete. Copy all of it, then try again.".into());
    };
    let server = server.trim();
    if !server.is_empty() && with_scheme(server) != setup.server {
        return Err(format!("That setup is for {}, not {server}.", setup.server));
    }
    if state
        .accounts()
        .iter()
        .any(|account| account.server == setup.server)
    {
        return Err(format!(
            "This computer already has an account on {}.",
            setup.server
        ));
    }
    let device = accounts::device_name();
    let pending = Pending::for_setup(DESKTOP_CLIENT_ID, &setup, &device, Reach::default())
        .await
        .map_err(|err| err.to_string())?;
    // Until the app has its own key, the browser reaches the server the
    // way this sign-in does.
    state.browser.serve(SETTING_UP, pending.client().clone());
    // On macOS, the browser reaches the server from another home only once
    // the person allows the proxy setting, so the app asks first. If they
    // don't, the browser still works at home.
    if !state.browser.allowed() {
        let app = Arc::clone(&state);
        let allowed = tauri::async_runtime::spawn_blocking(move || app.browser.allow()).await;
        if let Ok(Err(err)) = allowed {
            eprintln!("{err}");
        }
    }
    open(std::ffi::OsStr::new(&pending.url));
    let finished = tokio::select! {
        added = pending.finish() => added.map_err(|err| err.to_string()),
        () = state.cancel_sign_in.notified() => Err("Signing in was canceled.".into()),
    };
    // The account is listed for the browser before the setup's sign-in is
    // forgotten, so the setting stays as it is in between.
    let added = finished.and_then(|added| state.add(&name, device, added));
    state.browser.forget(SETTING_UP);
    added
}

/// An address as typed, such as `ourhome.dedyn.io`, with `https://`. A
/// server on this computer gets `http://`, since no certificate covers
/// those names and only a development server answers there.
fn with_scheme(server: &str) -> String {
    let server = server.trim().trim_end_matches('/');
    if server.contains("://") {
        return server.to_owned();
    }
    let host = match server.strip_prefix('[') {
        Some(rest) => rest.split(']').next().map(|host| format!("[{host}]")),
        None => server.split([':', '/']).next().map(str::to_owned),
    };
    match host.as_deref() {
        Some("127.0.0.1" | "localhost" | "[::1]") => format!("http://{server}"),
        _ => format!("https://{server}"),
    }
}

#[cfg(test)]
mod tests {
    use super::with_scheme;

    #[test]
    fn typed_addresses_get_a_scheme() {
        assert_eq!(
            with_scheme(" ourhome.dedyn.io/ "),
            "https://ourhome.dedyn.io"
        );
        assert_eq!(
            with_scheme("localhost.example"),
            "https://localhost.example"
        );
        assert_eq!(with_scheme("127.0.0.1:8080"), "http://127.0.0.1:8080");
        assert_eq!(with_scheme("localhost:8080"), "http://localhost:8080");
        assert_eq!(with_scheme("[::1]:8080"), "http://[::1]:8080");
        assert_eq!(
            with_scheme("https://127.0.0.1:8080"),
            "https://127.0.0.1:8080"
        );
    }
}

#[tauri::command]
async fn remove(state: State<'_, Arc<App>>, id: String) -> Result<(), String> {
    state.remove(&id).await
}

/// Renames an account, and its folder with it.
#[tauri::command]
async fn rename(
    state: State<'_, Arc<App>>,
    id: String,
    name: String,
) -> Result<AccountView, String> {
    check_name_except(&state, &name, Some(&id))?;
    state.rename(&id, &name).await
}

#[tauri::command]
fn open_folder(app: AppHandle, id: String) {
    open_folder_of(&app, &id);
}

#[tauri::command]
fn open_in_browser(app: AppHandle, id: String) {
    open_in_browser_of(&app, &id);
}

#[tauri::command]
fn open_app(app: AppHandle, id: String, web_app: String) {
    open_app_of(&app, &id, &web_app);
}

/// What the window says about the browser, such as why it can't reach
/// Accordion away from home.
#[tauri::command]
fn browser_note(state: State<'_, Arc<App>>) -> Option<browser::Note> {
    state.browser.note()
}

/// Asks for the Mac's password to point its proxy setting at the app, from
/// the window's **Allow**.
#[tauri::command]
async fn allow_browser(state: State<'_, Arc<App>>) -> Result<(), String> {
    let app = Arc::clone(&state);
    tauri::async_runtime::spawn_blocking(move || app.browser.allow())
        .await
        .map_err(|err| err.to_string())?
}

/// Syncs an account straight away, and answers with how many changes the
/// pass made.
#[tauri::command]
async fn sync_now(state: State<'_, Arc<App>>, id: String) -> Result<usize, String> {
    let app = Arc::clone(&state);
    app.sync_now(&id).await
}

#[tauri::command]
fn dismiss_notices(state: State<'_, Arc<App>>, id: String) {
    state.dismiss_notices(&id);
}

#[tauri::command]
fn allow_deletes(state: State<'_, Arc<App>>, id: String) {
    state.allow_deletes(&id);
}

#[tauri::command]
fn bring_back(state: State<'_, Arc<App>>, id: String) {
    state.bring_back(&id);
}
