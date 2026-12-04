//! Keeps each account in sync, and what the window and tray show about it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use accordion_sync::add::Added;
use accordion_sync::tunnel::{self, TunnelSetup};
use accordion_sync::{Client, Engine, Error, Reach, State, Via};
use http_body_util::BodyExt;
use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tokio::sync::{Notify, mpsc, oneshot};

use crate::accounts::{self, Account, Secrets};
use crate::apps;
use crate::browser::Browser;

/// How often to look for changes on this computer, and on the server if
/// live updates aren't coming through.
const EVERY: Duration = Duration::from_secs(5);
/// How long to wait before trying an unreachable server again.
const RETRY: Duration = Duration::from_secs(30);
/// How long to wait after the first failure, which is often only a
/// connection that ended, such as when the computer moved to another
/// network, before trying again.
const QUICK_RETRY: Duration = Duration::from_secs(2);
/// How many recent changes each account shows.
const RECENT: usize = 20;
/// How often an account without a tunnel asks the server for one, so
/// remote access turned on after the app started reaches it before anyone
/// leaves home.
const LOOK_FOR_TUNNEL: Duration = Duration::from_secs(5 * 60);
/// How often an account with a tunnel registers its key again, so its
/// setup follows a new port or address.
const RENEW_TUNNEL: Duration = Duration::from_secs(6 * 60 * 60);

/// What the window shows about an account.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Status {
    /// "starting", "synced", "offline", "signed_out", or "problem".
    pub state: &'static str,
    /// What's wrong, for "offline", "signed_out", and "problem".
    pub message: Option<String>,
    /// Things that need the person's attention, such as a conflict copy,
    /// newest first. They stay until the person dismisses them.
    pub notices: Vec<String>,
    /// What changed lately, newest first.
    pub recent: Vec<String>,
    /// Deletes waiting for the person to allow them.
    pub paused_deletes: usize,
    /// "tunnel" when it reaches the server away from home.
    pub via: Option<&'static str>,
    /// Why it can't reach the server away from home yet, from adding it.
    pub away: Option<String>,
    /// The apps that are on, such as `drive` and `notes`, once the server
    /// has said. The window and tray open them in the browser.
    pub apps: Option<Vec<&'static str>>,
}

#[derive(Clone, Serialize)]
pub struct AccountView {
    #[serde(flatten)]
    pub account: Account,
    pub status: Status,
}

/// What a pass someone asked for did: how many changes it made, or why
/// it couldn't sync.
type Outcome = Result<usize, String>;

/// Asks an account's sync to do something between passes.
enum Control {
    /// Syncs straight away, and answers once the pass is done.
    SyncNow(oneshot::Sender<Outcome>),
    AllowDeletes,
    BringBack,
}

struct Running {
    control: mpsc::UnboundedSender<Control>,
    task: tauri::async_runtime::JoinHandle<()>,
    // The account's place in File Explorer, while it's syncing.
    #[cfg(windows)]
    _connection: Option<cloud_files::Connection>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[derive(Default)]
struct Inner {
    accounts: Vec<Account>,
    status: HashMap<String, Status>,
    running: HashMap<String, Running>,
}

/// Everything the app is syncing.
pub struct App {
    handle: AppHandle,
    inner: Mutex<Inner>,
    /// Stops a sign-in through the browser that's waiting.
    pub cancel_sign_in: Notify,
    /// The browser's way to each account's server.
    pub browser: Browser,
}

impl App {
    pub fn new(handle: AppHandle) -> Result<Arc<Self>, String> {
        let accounts = accounts::load()?;
        let browser = Browser::start();
        for account in &accounts {
            browser.expect(&account.id, &account.server);
        }
        Ok(Arc::new(Self {
            handle,
            inner: Mutex::new(Inner {
                accounts,
                ..Inner::default()
            }),
            cancel_sign_in: Notify::new(),
            browser,
        }))
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|err| err.into_inner())
    }

    pub fn accounts(&self) -> Vec<Account> {
        self.inner().accounts.clone()
    }

    pub fn views(&self) -> Vec<AccountView> {
        let inner = self.inner();
        inner
            .accounts
            .iter()
            .map(|account| AccountView {
                account: account.clone(),
                status: inner.status.get(&account.id).cloned().unwrap_or_default(),
            })
            .collect()
    }

    pub fn account(&self, id: &str) -> Option<Account> {
        self.inner()
            .accounts
            .iter()
            .find(|account| account.id == id)
            .cloned()
    }

    /// Tells the window and the tray that something changed.
    fn changed(&self) {
        let _ = self.handle.emit("changed", ());
        crate::tray::update(&self.handle, &self.views());
    }

    /// Updates an account's status. The window and tray hear about it
    /// only if something changed, since each pass sets it, and redrawing
    /// would close what the person opened, such as the tray menu.
    fn set_status(&self, id: &str, update: impl FnOnce(&mut Status)) {
        let changed = {
            let mut inner = self.inner();
            let status = inner.status.entry(id.to_owned()).or_default();
            let before = status.clone();
            update(status);
            *status != before
        };
        if changed {
            self.changed();
        }
    }

    /// Starts syncing every account.
    pub fn start_all(self: &Arc<Self>) {
        for account in self.accounts() {
            self.start(account);
        }
    }

    fn start(self: &Arc<Self>, account: Account) {
        self.set_status(&account.id, |status| status.state = "starting");
        let app = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            if let Err(message) = app.run(account.clone()).await {
                app.set_status(&account.id, |status| {
                    status.state = "problem";
                    status.message = Some(message);
                });
            }
        });
    }

    /// Sets up an account's sync, and starts it.
    async fn run(self: &Arc<Self>, account: Account) -> Result<(), String> {
        let mut secrets = accounts::load_secrets(&account)?;
        // The tunnel follows the server's setup, as of now.
        let tunnel = refresh_tunnel(&account, &secrets).await;
        if tunnel != secrets.tunnel {
            secrets.tunnel = tunnel;
            accounts::save_secrets(&account, &secrets)?;
        }
        let client = Client::with_reach(
            &account.server,
            Some(secrets.token.clone()),
            Reach {
                tunnel: secrets.tunnel.clone(),
                ..Reach::default()
            },
        )
        .map_err(|err| err.to_string())?;
        // The browser's connections share the client's route and tunnel.
        self.browser.serve(&account.id, client.clone());
        let state_path = accounts::state_path(&account);
        if let Some(dir) = state_path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|err| format!("Accordion couldn't make {} ({err}).", dir.display()))?;
        }
        let state = State::open(&state_path).map_err(|err| {
            format!(
                "Accordion couldn't open what it knows about {} ({err}).",
                account.name
            )
        })?;
        std::fs::create_dir_all(&account.folder).map_err(|err| {
            format!(
                "Accordion couldn't make {} ({err}).",
                account.folder.display()
            )
        })?;
        let engine = Engine::new(
            client.clone(),
            state,
            account.folder.clone(),
            account.device.clone(),
        );
        #[cfg(windows)]
        let (engine, connection) = {
            let connection = crate::files::start(&account, client.clone()).map_err(|err| {
                format!(
                    "Accordion couldn't add {} to File Explorer ({err}).",
                    account.name
                )
            })?;
            (
                engine.with_on_demand(Arc::new(crate::files::Files)),
                connection,
            )
        };
        let (control, controls) = mpsc::unbounded_channel();
        let app = Arc::clone(self);
        let task = tauri::async_runtime::spawn(keep_in_sync(
            app,
            account.clone(),
            engine,
            client,
            controls,
        ));
        self.inner().running.insert(
            account.id.clone(),
            Running {
                control,
                task,
                #[cfg(windows)]
                _connection: Some(connection),
            },
        );
        Ok(())
    }

    fn send(&self, id: &str, control: Control) {
        if let Some(running) = self.inner().running.get(id) {
            let _ = running.control.send(control);
        }
    }

    pub fn dismiss_notices(&self, id: &str) {
        self.set_status(id, |status| status.notices.clear());
    }

    /// Syncs an account straight away, and says what the pass did, so the
    /// window can show it.
    pub async fn sync_now(&self, id: &str) -> Outcome {
        let (reply, outcome) = oneshot::channel();
        self.send(id, Control::SyncNow(reply));
        // Without an answer, the account isn't syncing, or stopped before
        // the pass ended, such as for a rename.
        outcome.await.unwrap_or_else(|_| {
            let status = self.inner().status.get(id).cloned().unwrap_or_default();
            Err(match status.state {
                "starting" => {
                    "Accordion is still starting this account. Try again in a moment.".into()
                }
                _ => status.message.unwrap_or_else(|| {
                    "Accordion stopped syncing this account before it finished. Try again.".into()
                }),
            })
        })
    }

    pub fn allow_deletes(&self, id: &str) {
        self.send(id, Control::AllowDeletes);
    }

    pub fn bring_back(&self, id: &str) {
        self.send(id, Control::BringBack);
    }

    /// Adds an account that just signed in, and starts syncing it.
    pub fn add(
        self: &Arc<Self>,
        name: &str,
        device: String,
        added: Added,
    ) -> Result<AccountView, String> {
        let name = name.trim();
        let name = if name.is_empty() {
            accounts::host_of(&added.server)
        } else {
            name.to_owned()
        };
        let folder = accounts::folder_for(&name);
        let account = Account {
            id: accounts::new_id(),
            name: name.clone(),
            server: added.server,
            folder,
            device,
            username: added.signed_in.username,
            display_name: added.signed_in.display_name,
        };
        {
            let mut inner = self.inner();
            if let Some(other) = inner.accounts.iter().find(|other| {
                other.name.eq_ignore_ascii_case(&account.name) || other.folder == account.folder
            }) {
                return Err(format!(
                    "There's already an account named {}. Choose another name.",
                    other.name
                ));
            }
            accounts::save_secrets(
                &account,
                &Secrets {
                    token: added.signed_in.token,
                    tunnel: added.tunnel,
                },
            )?;
            inner.accounts.push(account.clone());
            accounts::save(&inner.accounts)?;
        }
        self.browser.expect(&account.id, &account.server);
        crate::autostart::turn_on();
        if let Some(problem) = added.signed_in.tunnel_problem {
            self.set_status(&account.id, |status| {
                status.away = Some(format!(
                    "This computer syncs at home, but not away from home yet: {problem}"
                ));
            });
        }
        self.start(account.clone());
        Ok(AccountView {
            account: account.clone(),
            status: self
                .inner()
                .status
                .get(&account.id)
                .cloned()
                .unwrap_or_default(),
        })
    }

    /// Renames an account, and its folder with it, so the two always
    /// match: the folder keeps its place and only its name changes, so
    /// nothing is copied or synced again. If the folder can't be renamed,
    /// such as while a program has a file in it open, the account keeps
    /// its old name too.
    pub async fn rename(self: &Arc<Self>, id: &str, name: &str) -> Result<AccountView, String> {
        let name = name.trim();
        let Some(account) = self.account(id) else {
            return Err("That account isn't on this computer anymore.".into());
        };
        if account.name == name {
            return self
                .view(id)
                .ok_or_else(|| "That account isn't on this computer anymore.".into());
        }
        let folder = accounts::folder_for(name);
        // A name that differs only in capitals is the same folder to
        // Windows and macOS, and renaming it changes only the capitals.
        let same_folder = folder.to_string_lossy().to_lowercase()
            == account.folder.to_string_lossy().to_lowercase();
        if !same_folder && std::fs::symlink_metadata(&folder).is_ok() {
            return Err(format!(
                "There's already a folder named {} in your user folder. Choose another name, \
                 or move that folder first.",
                folder.file_name().unwrap_or_default().to_string_lossy()
            ));
        }
        let running = {
            let mut inner = self.inner();
            // Until an account has started, its sync could still make the
            // folder under its old name.
            if !inner.running.contains_key(id)
                && inner
                    .status
                    .get(id)
                    .is_some_and(|status| status.state == "starting")
            {
                return Err(format!(
                    "Accordion is still starting {}. Try again in a moment.",
                    account.name
                ));
            }
            // Starting again, as far as the window and another rename are
            // concerned, until the account restarts under its new name.
            if let Some(status) = inner.status.get_mut(id) {
                status.state = "starting";
            }
            inner.running.remove(id)
        };
        self.changed();
        // The sync stops before the folder moves, so nothing writes to it
        // under its old name meanwhile.
        if let Some(mut running) = running {
            running.task.abort();
            let _ = (&mut running.task).await;
        }
        // On Windows the folder stays registered with File Explorer while
        // it's renamed: unregistering it would delete every placeholder.
        // Starting the account registers it again at its new path, which
        // moves the registration, and the placeholders work as before.
        if let Err(err) = rename_folder(&account.folder, &folder).await {
            self.start(account.clone());
            let folder_name = account
                .folder
                .file_name()
                .unwrap_or_default()
                .to_string_lossy();
            return Err(if err.kind() == std::io::ErrorKind::PermissionDenied {
                format!(
                    "{} keeps its name, since a program is using something in the folder \
                     {folder_name}. Close that program, then try again.",
                    account.name
                )
            } else {
                format!(
                    "{} keeps its name, since Accordion couldn't rename the folder \
                     {folder_name} ({err}).",
                    account.name
                )
            });
        }
        let renamed = Account {
            name: name.to_owned(),
            folder: folder.clone(),
            ..account.clone()
        };
        let saved = {
            let mut inner = self.inner();
            let before = inner.accounts.clone();
            for each in &mut inner.accounts {
                if each.id == id {
                    *each = renamed.clone();
                }
            }
            let saved = accounts::save(&inner.accounts);
            if saved.is_err() {
                inner.accounts = before;
            }
            saved
        };
        if let Err(err) = saved {
            // The folder goes back, so it still matches the saved name.
            let _ = rename_folder(&folder, &account.folder).await;
            self.start(account);
            return Err(err);
        }
        self.start(renamed);
        self.view(id)
            .ok_or_else(|| "That account isn't on this computer anymore.".into())
    }

    fn view(&self, id: &str) -> Option<AccountView> {
        self.views().into_iter().find(|view| view.account.id == id)
    }

    /// Stops syncing an account, signs this computer out of it, and
    /// forgets it. Its files that are on this computer stay.
    pub async fn remove(&self, id: &str) -> Result<(), String> {
        let Some(account) = self.account(id) else {
            return Ok(());
        };
        let secrets = accounts::load_secrets(&account).ok();
        {
            let mut inner = self.inner();
            inner.accounts.retain(|account| account.id != id);
            accounts::save(&inner.accounts)?;
            inner.running.remove(id);
            inner.status.remove(id);
        }
        self.browser.forget(id);
        #[cfg(windows)]
        if let Err(err) = crate::files::stop(&account) {
            eprintln!("couldn't take {} out of File Explorer: {err}", account.name);
        }
        // Best effort: if the server can't be reached, the session stays
        // listed in Accordion's Settings, where it can be signed out.
        if let Some(secrets) = &secrets
            && let Ok(client) = Client::with_reach(
                &account.server,
                Some(secrets.token.clone()),
                Reach {
                    tunnel: secrets.tunnel.clone(),
                    ..Reach::default()
                },
            )
        {
            let _ = tokio::time::timeout(Duration::from_secs(10), client.sign_out()).await;
        }
        accounts::forget_secrets(&account);
        let _ = std::fs::remove_file(accounts::state_path(&account));
        self.changed();
        Ok(())
    }
}

/// Renames an account's folder in place. A folder that's gone, such as one
/// the person deleted, is fine: starting the account makes it again. Search
/// or antivirus often hold a file for a moment, so it tries a few times.
async fn rename_folder(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    let mut tries = 0;
    loop {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound && !from.exists() => {
                return Ok(());
            }
            Err(err) if tries == 4 => return Err(err),
            Err(_) => {
                tries += 1;
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
    }
}

/// Registers the account's tunnel key again, so its setup follows the
/// server's address and port, or registers a new key if remote access was
/// turned on since. Unchanged if the server can't be reached.
async fn refresh_tunnel(account: &Account, secrets: &Secrets) -> Option<TunnelSetup> {
    let client = Client::with_reach(
        &account.server,
        Some(secrets.token.clone()),
        Reach {
            tunnel: secrets.tunnel.clone(),
            ..Reach::default()
        },
    )
    .ok()?;
    let private_key = secrets
        .tunnel
        .as_ref()
        .map_or_else(|| tunnel::new_key().0, |tunnel| tunnel.private_key.clone());
    let public_key = tunnel::public_key(&private_key)?;
    match client.register_tunnel(&public_key).await {
        Ok(reply) => Some(reply.with_key(private_key)),
        Err(_) => secrets.tunnel.clone(),
    }
}

/// Keeps a renewed tunnel setup with the account, so the next start uses it
/// even if the server can't be reached then. If saving fails, the next
/// start registers the key again.
fn keep_tunnel(account: &Account, setup: TunnelSetup) {
    if let Ok(mut secrets) = accounts::load_secrets(account) {
        secrets.tunnel = Some(setup);
        let _ = accounts::save_secrets(account, &secrets);
    }
}

/// Syncs one account until it's removed or the app quits: as soon as live
/// updates say something changed, and every few seconds for this
/// computer's changes.
async fn keep_in_sync(
    app: Arc<App>,
    account: Account,
    mut engine: Engine,
    client: Client,
    mut controls: mpsc::UnboundedReceiver<Control>,
) {
    let id = account.id.clone();
    let changed = Arc::new(Notify::new());
    let listening = tokio::spawn(listen(
        Arc::clone(&app),
        id.clone(),
        client.clone(),
        Arc::clone(&changed),
    ));
    let _stop_listening = AbortOnDrop(listening.abort_handle());
    // Moving to another network, such as from home's Wi-Fi to a phone's,
    // ends the old connections at once and syncs straight away, the right
    // way for the new network.
    let following = tokio::spawn({
        let (client, changed) = (client.clone(), Arc::clone(&changed));
        async move { client.follow_network(|| changed.notify_one()).await }
    });
    let _stop_following = AbortOnDrop(following.abort_handle());
    let mut failures = 0;
    // Sync now presses waiting for the pass's outcome.
    let mut asked = Vec::new();
    // Starting the account registered the tunnel just now.
    let mut renewed = Instant::now();
    loop {
        match engine.sync().await {
            Ok(report) => {
                failures = 0;
                answer(&mut asked, &Ok(report.done.len()));
                let via = match client.via() {
                    Some(Via::Tunnel) => Some("tunnel"),
                    _ => None,
                };
                app.set_status(&id, |status| {
                    status.state = "synced";
                    status.message = None;
                    status.via = via;
                    status.paused_deletes = report.paused_deletes;
                    // A problem that stays, such as a file that can't
                    // upload, is shown once.
                    for notice in &report.notices {
                        if !status.notices.contains(notice) {
                            status.notices.insert(0, notice.clone());
                        }
                    }
                    status.notices.truncate(RECENT);
                    for line in report.done.iter().rev() {
                        status.recent.insert(0, line.clone());
                    }
                    status.recent.truncate(RECENT);
                });
                let due = if client.has_tunnel() {
                    RENEW_TUNNEL
                } else {
                    LOOK_FOR_TUNNEL
                };
                if renewed.elapsed() >= due {
                    renewed = Instant::now();
                    // With remote access off, the server says no, and the
                    // account keeps what it has.
                    if let Ok(Some(setup)) = client.renew_tunnel().await {
                        keep_tunnel(&account, setup);
                    }
                }
                #[cfg(windows)]
                {
                    let folder = account.folder.clone();
                    let _ =
                        tokio::task::spawn_blocking(move || crate::files::keep_as_asked(&folder))
                            .await;
                }
            }
            Err(Error::SignedOut) => {
                let message = format!(
                    "This computer was signed out of {}. Remove the account, then add it again.",
                    account.name
                );
                answer(&mut asked, &Err(message.clone()));
                app.set_status(&id, |status| {
                    status.state = "signed_out";
                    status.message = Some(message);
                });
                return;
            }
            Err(err) if err.is_temporary() => {
                failures += 1;
                // One failure is often a connection that just ended, so
                // try again soon before saying the server can't be reached.
                // A Sync now press hears after that try.
                if failures == 1 {
                    if !wait(
                        &mut engine,
                        &mut controls,
                        &mut asked,
                        &changed,
                        QUICK_RETRY,
                    )
                    .await
                    {
                        return;
                    }
                    continue;
                }
                let away = if client.has_tunnel() {
                    " If you're away from home, the network you're on may be blocking \
                     Accordion's tunnel."
                } else {
                    ""
                };
                let message = format!("{err}{away} Accordion tries again every 30 seconds.");
                answer(&mut asked, &Err(message.clone()));
                app.set_status(&id, |status| {
                    status.state = "offline";
                    status.message = Some(message);
                });
                if !wait(&mut engine, &mut controls, &mut asked, &changed, RETRY).await {
                    return;
                }
                continue;
            }
            Err(err) => {
                answer(&mut asked, &Err(err.to_string()));
                app.set_status(&id, |status| {
                    status.state = "problem";
                    status.message = Some(err.to_string());
                });
            }
        }
        if !wait(&mut engine, &mut controls, &mut asked, &changed, EVERY).await {
            return;
        }
    }
}

/// Tells everyone who pressed Sync now what the pass did.
fn answer(asked: &mut Vec<oneshot::Sender<Outcome>>, outcome: &Outcome) {
    for reply in asked.drain(..) {
        // The window may have closed meanwhile.
        let _ = reply.send(outcome.clone());
    }
}

/// Waits for the next pass. Returns `false` once the app no longer wants
/// this account synced.
async fn wait(
    engine: &mut Engine,
    controls: &mut mpsc::UnboundedReceiver<Control>,
    asked: &mut Vec<oneshot::Sender<Outcome>>,
    changed: &Notify,
    every: Duration,
) -> bool {
    tokio::select! {
        control = controls.recv() => match control {
            None => return false,
            Some(Control::SyncNow(reply)) => asked.push(reply),
            Some(Control::AllowDeletes) => engine.allow_deletes = true,
            Some(Control::BringBack) => {
                let _ = engine.bring_back();
            }
        },
        () = changed.notified() => {}
        () = tokio::time::sleep(every) => {}
    }
    true
}

struct AbortOnDrop(tokio::task::AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Wakes the account's sync when live updates say Drive changed, and
/// follows the apps that are on. If the stream drops, it opens it again.
async fn listen(app: Arc<App>, id: String, client: Client, changed: Arc<Notify>) {
    loop {
        if let Ok(mut body) = client.live().await {
            // An admin may have turned apps on or off while the stream
            // was closed.
            follow_apps(&app, &id, &client).await;
            while let Some(Ok(frame)) = body.frame().await {
                let Ok(data) = frame.into_data() else {
                    continue;
                };
                if contains(&data, b"drive.") {
                    changed.notify_one();
                }
                if contains(&data, b"event: modules") {
                    follow_apps(&app, &id, &client).await;
                }
            }
        }
        tokio::time::sleep(EVERY).await;
    }
}

/// Asks the server which apps are on. The account keeps what it had if
/// the server can't say.
async fn follow_apps(app: &App, id: &str, client: &Client) {
    if let Ok(modules) = client.modules().await {
        app.set_status(id, |status| status.apps = Some(apps::on(&modules)));
    }
}

fn contains(data: &[u8], part: &[u8]) -> bool {
    data.windows(part.len()).any(|window| window == part)
}
