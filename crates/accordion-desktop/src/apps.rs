//! The apps each account's server offers in the browser, as the web app's
//! grid shows them, so the window and tray can open one directly.

/// An app the desktop app knows: its module's ID, its name, and where it
/// starts in the web app.
pub struct WebApp {
    pub id: &'static str,
    pub name: &'static str,
    pub home: &'static str,
}

/// In the web app's grid's order.
pub const APPS: &[WebApp] = &[
    WebApp {
        id: "drive",
        name: "Drive",
        home: "/drive/start",
    },
    WebApp {
        id: "notes",
        name: "Notes",
        home: "/notes/",
    },
    WebApp {
        id: "docs",
        name: "Docs",
        home: "/docs/",
    },
];

/// The apps among a server's modules that the desktop app knows. A newer
/// server's other modules wait for a desktop app that knows them, as they
/// do in the web app's grid.
pub fn on(modules: &[String]) -> Vec<&'static str> {
    APPS.iter()
        .filter(|app| modules.iter().any(|module| module == app.id))
        .map(|app| app.id)
        .collect()
}

pub fn find(id: &str) -> Option<&'static WebApp> {
    APPS.iter().find(|app| app.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_grids_order_and_leaves_out_unknown_modules() {
        let modules = ["docs", "calendar", "drive"].map(String::from);
        assert_eq!(on(&modules), ["drive", "docs"]);
        assert!(on(&[]).is_empty());
    }
}
