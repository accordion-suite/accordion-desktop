//! The icon in the system tray, or the menu bar on macOS, which shows how
//! syncing is going, and its menu.

use tauri::AppHandle;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

use crate::syncing::AccountView;

const ID: &str = "main";

/// Where a computer shows an account's folder.
pub const FILE_MANAGER: &str = if cfg!(windows) {
    "File Explorer"
} else if cfg!(target_os = "macos") {
    "Finder"
} else {
    "your files"
};

pub fn create(app: &AppHandle, accounts: &[AccountView]) -> tauri::Result<()> {
    let mut tray = TrayIconBuilder::with_id(ID)
        .tooltip("Accordion")
        .menu(&menu(app, accounts)?)
        // On macOS, menu bar icons open their menu on a click. On Windows,
        // a click opens the window and a right-click the menu.
        .show_menu_on_left_click(cfg!(target_os = "macos"))
        .on_menu_event(|app, event| match event.id().as_ref() {
            "show" => crate::show_window(app),
            "quit" => app.exit(0),
            id => {
                if let Some(account) = id.strip_prefix("open:") {
                    crate::open_folder_of(app, account);
                } else if let Some(account) = id.strip_prefix("browse:") {
                    crate::open_in_browser_of(app, account);
                } else if let Some((account, web_app)) = id
                    .strip_prefix("app:")
                    .and_then(|rest| rest.split_once(':'))
                {
                    crate::open_app_of(app, account, web_app);
                }
            }
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
                && !cfg!(target_os = "macos")
            {
                crate::show_window(tray.app_handle());
            }
        });
    // macOS draws a menu bar icon in the menu bar's own color, from the
    // icon's shape, so it suits light and dark menu bars.
    #[cfg(target_os = "macos")]
    {
        tray = tray.icon_templated(tauri::include_image!("icons/menu-bar.png"));
    }
    #[cfg(not(target_os = "macos"))]
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

fn menu(app: &AppHandle, accounts: &[AccountView]) -> tauri::Result<Menu<tauri::Wry>> {
    let menu = Menu::new(app)?;
    // Accordion's apps in the default browser. With more than one account,
    // each is named. Until the server says which apps are on, or if none
    // are, the item opens the server's start page.
    for view in accounts {
        let label = if accounts.len() == 1 {
            "Open Accordion".to_owned()
        } else {
            format!("Open Accordion ({})", view.account.name)
        };
        let on = view.status.apps.as_deref().unwrap_or_default();
        if on.is_empty() {
            menu.append(&MenuItem::with_id(
                app,
                format!("browse:{}", view.account.id),
                label,
                true,
                None::<&str>,
            )?)?;
            continue;
        }
        let submenu = Submenu::new(app, label, true)?;
        for web_app in on.iter().filter_map(|id| crate::apps::find(id)) {
            submenu.append(&MenuItem::with_id(
                app,
                format!("app:{}:{}", view.account.id, web_app.id),
                web_app.name,
                true,
                None::<&str>,
            )?)?;
        }
        menu.append(&submenu)?;
    }
    for view in accounts {
        menu.append(&MenuItem::with_id(
            app,
            format!("open:{}", view.account.id),
            format!("Open Accordion ({}) in {FILE_MANAGER}", view.account.name),
            true,
            None::<&str>,
        )?)?;
    }
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    // Grayed out: it's there to read, such as when asked which version
    // this is.
    menu.append(&MenuItem::with_id(
        app,
        "version",
        format!("Version {}", env!("CARGO_PKG_VERSION")),
        false,
        None::<&str>,
    )?)?;
    menu.append(&MenuItem::with_id(
        app,
        "show",
        "Show sync status",
        true,
        None::<&str>,
    )?)?;
    menu.append(&MenuItem::with_id(
        app,
        "quit",
        "Quit Accordion",
        true,
        None::<&str>,
    )?)?;
    Ok(menu)
}

/// Shows how syncing is going in the icon's tooltip, and keeps the menu's
/// accounts up to date.
pub fn update(app: &AppHandle, accounts: &[AccountView]) {
    let Some(tray) = app.tray_by_id(ID) else {
        return;
    };
    let tooltip = summary(accounts);
    let _ = tray.set_tooltip(Some(&tooltip));
    if let Ok(menu) = menu(app, accounts) {
        let _ = tray.set_menu(Some(menu));
    }
}

fn summary(accounts: &[AccountView]) -> String {
    if accounts.is_empty() {
        return "Accordion: add an account to start syncing".into();
    }
    let trouble: Vec<&str> = accounts
        .iter()
        .filter(|view| matches!(view.status.state, "offline" | "signed_out" | "problem"))
        .map(|view| view.account.name.as_str())
        .collect();
    if !trouble.is_empty() {
        return format!("Accordion: can't sync {}", trouble.join(", "));
    }
    if accounts.iter().any(|view| view.status.paused_deletes > 0) {
        return "Accordion: waiting for you to allow deletes".into();
    }
    if accounts.iter().any(|view| view.status.state == "starting") {
        return "Accordion: starting".into();
    }
    "Accordion: up to date".into()
}
