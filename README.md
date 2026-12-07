# Accordion Desktop

The Accordion desktop app for Windows, macOS, and Linux: it keeps your Drive files in sync with your own server, in File Explorer and Finder. It's built with Tauri over the shared sync engine in `accordion-core`'s `accordion-sync` crate ([decision 23](https://github.com/accordion-suite/accordion/blob/main/docs/decisions/0023-sync.md)).

The Windows app is in early testing. The macOS app is being built, starting with a folder kept in full; files on demand in Finder come later with File Provider. On Linux, `accordion-sync` in `accordion-core` is the command-line client that syncs a plain folder.

This repo is part of [Accordion](https://github.com/accordion-suite/accordion), a self-hosted, zero-telemetry replacement for Google Workspace. Please open issues in the [main repo](https://github.com/accordion-suite/accordion/issues).

## What it does on Windows

- **Each account is in File Explorer's navigation pane,** named like **Accordion (Home)**, with **My Drive** and **Shared with me** inside, and a folder beside them for each app, such as **Notes** and **Docs** ([decision 32](https://github.com/accordion-suite/accordion/blob/main/docs/decisions/0032-a-place-for-each-apps-files.md)).
- **Files download when you open them -** Until then, each one is a placeholder with its name, size, and date. **Always keep on this device** and **Free up space** in File Explorer's menu work as they do for OneDrive.
- **The app lives in the system tray,** and starts when you sign in to Windows. Closing its window leaves it syncing. **Quit Accordion** in the tray menu stops it.
- **The app's version** shows at the bottom of its window and in the tray menu, so you can tell which one you have.
- **Adding an account** signs in through your browser, or with a code from Accordion's **Settings** > **Apps and devices**. Away from home, the whole setup under the QR code works too. Each account reaches its server through its own tunnel when you're away. If remote access is turned on after the app started, the account gets its tunnel within five minutes while it's home, with no restart. Moving to another network, such as from home's Wi-Fi to a phone's, switches between the direct way and the tunnel within a few seconds.
- **A setup from an admin** sets up a computer in another home ([decision 25](https://github.com/accordion-suite/accordion/blob/main/docs/decisions/0025-the-browser-away-from-home.md)). An admin makes one on the **People** page and sends it. Pasted into **Paste a setup or code instead**, it opens the browser through the app's proxy and the setup's temporary tunnel, at the welcome page for someone new or the sign-in page otherwise. The person signs in as themselves and selects **Allow**, and the app then uses its own tunnel.
- **Your browser reaches Accordion away from home too** ([decision 25](https://github.com/accordion-suite/accordion/blob/main/docs/decisions/0025-the-browser-away-from-home.md)). The app runs a small proxy on this computer and sets Windows' proxy setup script for you, so your servers' names go through each account's tunnel when you're away, and everything else goes as before. If the computer already has a proxy or a script, the app leaves it alone and says so. Quitting the app, removing its last account, or uninstalling it removes the setting.
- **Each account's apps open in your browser.** **Apps** on an account's card, and **Open Accordion** in the tray menu, list the apps that are on in that account's Accordion, such as Drive, Notes, and Docs, and follow an admin turning them on or off. Until the server has said which are on, **Open in browser** opens its start page.
- **Session tokens and tunnel keys are in Windows' Credential Manager -** The list of accounts is in `%APPDATA%\Accordion`, and what each folder last agreed with its server is in `%LOCALAPPDATA%\Accordion\state`.
- **Renaming an account** with **Rename** on its card renames its folder too, so the name in the window, the tray, and File Explorer always matches the folder. The folder stays where it is, so nothing is copied or downloaded again, and files that weren't downloaded stay that way. If a program is using something in the folder, the account keeps its old name, and the window says to close that program and try again.
- **Removing an account** signs this computer out of it. Files you kept on the computer stay, and placeholders whose contents were never downloaded go.
- **The window can be light, dark, or Auto,** which follows Windows' setting, from the switch at its top. The choice stays for the next time it opens.

## What it does on macOS

The first macOS version keeps each account in a plain folder, the way the Linux client does, while File Provider waits for the Apple Developer Program (decision 23's macOS plan).

- **Each account is a folder in your home folder,** named like **Accordion (Home)**, with every file kept on the Mac. **Open in Finder** in the window or the menu opens it.
- **The app lives in the menu bar,** with no Dock icon, and starts when you sign in to the Mac through a launch agent in `~/Library/LaunchAgents`. It doesn't add one while it runs from the disk image or from Downloads, since that place is gone by the next sign-in.
- **Session tokens and tunnel keys are in the Keychain,** as passwords for the service `Accordion`. The list of accounts and each folder's sync state are in `~/Library/Application Support/Accordion`.
- **Your browser reaches Accordion away from home** once you select **Allow** in the window, or when a setup from an admin asks. macOS asks for your Mac's password once, since only an admin can change its proxy setting. Every network service, such as Wi-Fi and Ethernet, then uses the app's proxy script, and the setting stays when you quit the app, since browsers go direct when the app isn't there to answer. A server you add later reaches a browser that's already open after you restart the browser.
- **Removing an account** signs this Mac out of it. Its folder stays as it is.
- **The window can be light, dark, or Auto,** which follows the Mac's appearance, from the switch at its top.

## Crates

| Crate | What it is |
|---|---|
| `crates/accordion-desktop` | The Tauri app: the tray icon, the window in `ui/`, accounts, and a sync loop for each account. |
| `crates/cloud-files` | Windows' Cloud Files API, through the `windows` crate: sync roots, placeholders, and sending a file's contents when something opens it. |

The engine decides what goes where. On Windows, the app gives it an `OnDemand` (`src/files.rs`), so files arrive as placeholders instead of downloading.

## Building

The app builds on Windows with the Visual Studio Build Tools and Rust's MSVC toolchain. WebView2 comes with Windows 10 and 11. On macOS, it builds with the Xcode command line tools, and `cargo tauri build --target universal-apple-darwin` makes the disk image in `target/universal-apple-darwin/release/bundle/dmg`, after `rustup target add aarch64-apple-darwin x86_64-apple-darwin`.

```powershell
cargo build -p accordion-desktop
cargo clippy --workspace --all-targets
cargo test --workspace
```

To build the installer, install the Tauri CLI, then build from the app's folder. The installer is in `target\release\bundle\nsis`.

```powershell
cargo install --locked tauri-cli --version 2.12.4
cd crates\accordion-desktop
cargo tauri build
```

On Linux, Tauri needs GTK and WebKit: `libwebkit2gtk-4.1-dev`, `libgtk-3-dev`, `libayatana-appindicator3-dev`, `librsvg2-dev`, and `libxdo-dev`.

### Trying a build

Set `ACCORDION_DESKTOP_HOME` to a folder to keep a build's list of accounts and sync state apart from your own. Its sign-ins still go in Credential Manager, under a new name for each account. A build started that way doesn't turn on starting at sign-in.

`crates/accordion-desktop/examples/try-browser.rs` tries the browser's proxy and the computer's setting on their own, with no account: it serves a server's name for a number of seconds, says each time a browser connection goes through it, then removes the setting. On macOS it asks for the Mac's password first, and the setting stays.

```powershell
cargo run -p accordion-desktop --example try-browser -- https://ourhome.dedyn.io 60
```

`crates/cloud-files/examples/try-root.rs` tries the Cloud Files calls on their own, with made-up files:

```powershell
cargo run -p cloud-files --example try-root -- register C:\path\to\folder
cargo run -p cloud-files --example try-root -- selftest C:\path\to\folder
cargo run -p cloud-files --example try-root -- unregister
```

## Releases

Pushing a version tag builds the Windows installer and the macOS disk image on GitHub's runners, and drafts a pre-release with both (`.github/workflows/release.yml`). They're named `Accordion-windows-setup.exe` and `Accordion-mac.dmg`, without the version, so `releases/latest/download/` links keep working once releases stop being pre-releases. Until then, the server finds the newest release through GitHub's API for the web app's welcome. The first alphas aren't signed, so Windows warns before the installer runs, and macOS stops the app until it's allowed in **System Settings** > **Privacy & Security**. The release notes walk through both. [Decision 24](https://github.com/accordion-suite/accordion/blob/main/docs/decisions/0024-signing-the-apps.md) explains how signing comes next.

## License

[AGPL-3.0 or later](LICENSE)
