// The desktop app's window: the accounts this computer syncs, how each is
// going, and adding one. The app itself does the syncing, so this page
// only shows what it says and passes on what the person asks for.

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const $ = (id) => document.getElementById(id);

// On macOS, each account is a folder kept in full, shown in Finder. On
// Windows, it's in File Explorer, and files download when opened.
const MAC = navigator.userAgent.includes("Macintosh");
const FILE_MANAGER = MAC ? "Finder" : "File Explorer";

const STATES = {
  starting: ["Starting", "waiting"],
  synced: ["Up to date", "ok"],
  offline: ["Can't reach the server", "warning"],
  signed_out: ["Signed out", "bad"],
  problem: ["Problem", "bad"],
};

// The apps a server can have on, in the web app's grid's order, drawn as
// the web app draws them: 24 units square, in the text's color.
const LINE = { fill: "none", stroke: "currentColor", "stroke-width": "1.8", "stroke-linecap": "round", "stroke-linejoin": "round" };
const APPS = {
  drive: {
    name: "Drive",
    shapes: [
      ["path", { d: "M5 4h14l3 8v6a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2v-6zm.9 2-2.2 6h16.6l-2.2-6zM4 14v4h16v-4zm12 1h2v2h-2z", fill: "currentColor" }],
    ],
  },
  notes: {
    name: "Notes",
    shapes: [
      ["path", { d: "M6 3.5h12a1.5 1.5 0 0 1 1.5 1.5v9.5l-5 5H6A1.5 1.5 0 0 1 4.5 18V5A1.5 1.5 0 0 1 6 3.5Z", ...LINE }],
      ["path", { d: "M19.5 14.5h-4a1 1 0 0 0-1 1v4M8 8h8M8 11.5h5", ...LINE }],
    ],
  },
  docs: {
    name: "Docs",
    shapes: [
      ["path", { d: "M7 3.5h7.5l4 4V19a1.5 1.5 0 0 1-1.5 1.5H7A1.5 1.5 0 0 1 5.5 19V5A1.5 1.5 0 0 1 7 3.5Z", ...LINE }],
      ["path", { d: "M14.5 3.5v4h4M8.5 11.5h7M8.5 14.5h7M8.5 17.5h4.5", ...LINE }],
    ],
  },
};
// Nine dots, as the web app's grid button has.
const GRID = [5, 12, 19].flatMap((x) => [5, 12, 19].map((y) => ["circle", { cx: x, cy: y, r: 2, fill: "currentColor" }]));

let accounts = [];
let byCode = false;
let busy = false;
// What was drawn last, so the same accounts aren't drawn again.
let drawn = "";
// Accounts whose Recent changes are expanded, which stay expanded when the
// window redraws.
const expanded = new Set();
// Accounts syncing because the person selected Sync now, and what each
// one's last Sync now did, as {text, error}.
const syncing = new Set();
const synced = new Map();
// How long Syncing… shows at least, so a quick pass is still seen.
const SYNCING_AT_LEAST = 600;

function element(tag, props = {}, ...children) {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(props)) {
    if (key === "class") node.className = value;
    else if (key.startsWith("on")) node.addEventListener(key.slice(2), value);
    else node.setAttribute(key, value);
  }
  for (const child of children.flat()) {
    if (child == null || child === false) continue;
    node.append(typeof child === "string" ? document.createTextNode(child) : child);
  }
  return node;
}

function icon(shapes) {
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("class", "icon");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("aria-hidden", "true");
  for (const [tag, attributes] of shapes) {
    const shape = document.createElementNS("http://www.w3.org/2000/svg", tag);
    for (const [key, value] of Object.entries(attributes)) shape.setAttribute(key, value);
    svg.append(shape);
  }
  return svg;
}

/** The account's apps that this window knows, once the server has said. */
function appsOf(view) {
  return (view.status.apps ?? []).filter((id) => APPS[id]);
}

/** Apps opens a menu of the account's apps. Until the server says which
 * are on, or if none are, Open in browser opens its start page. */
function appsButton(view) {
  if (appsOf(view).length === 0) {
    return element(
      "button",
      { type: "button", class: "secondary", "data-key": `${view.id}:browse`, onclick: () => invoke("open_in_browser", { id: view.id }) },
      "Open in browser",
    );
  }
  return element(
    "button",
    {
      type: "button",
      class: "secondary with-icon",
      "data-key": `${view.id}:apps`,
      "aria-haspopup": "menu",
      "aria-expanded": String(menuFor === view.id),
      onclick: (event) => (menuFor === view.id ? closeMenu() : openMenu(view.id, event.detail === 0)),
    },
    icon(GRID),
    "Apps",
  );
}

// The account whose apps menu is open. The menu lives outside the cards,
// so it stays open when they're drawn again.
let menuFor = null;
let menuApps = "";

function menuButton() {
  return menuFor && $("accounts").querySelector(`[data-key="${CSS.escape(`${menuFor}:apps`)}"]`);
}

function openMenu(id, byKeyboard) {
  closeMenu();
  menuFor = id;
  menuApps = "";
  $("apps-menu").hidden = false;
  placeMenu();
  // Opened with the keyboard, the first app gets focus, as in the web app.
  const first = $("apps-menu").querySelector("[role=menuitem]");
  if (byKeyboard) first?.focus();
  else $("apps-menu").focus();
}

function closeMenu({ focusButton = false } = {}) {
  if (!menuFor) return;
  const button = menuButton();
  menuFor = null;
  $("apps-menu").hidden = true;
  button?.setAttribute("aria-expanded", "false");
  if (focusButton) button?.focus();
}

/** Fills the menu with the account's apps, and puts it under its button,
 * or above it if there's no room below. */
function placeMenu() {
  const view = accounts.find((view) => view.id === menuFor);
  const button = menuButton();
  if (!view || !button) {
    closeMenu();
    return;
  }
  button.setAttribute("aria-expanded", "true");
  const menu = $("apps-menu");
  const apps = appsOf(view);
  if (apps.join() !== menuApps) {
    menuApps = apps.join();
    const focused = document.activeElement?.closest("#apps-menu [data-app]")?.dataset.app;
    menu.querySelector(".menu-items").replaceChildren(
      ...apps.map((app) =>
        element(
          "button",
          {
            type: "button",
            role: "menuitem",
            tabindex: "-1",
            "data-app": app,
            onclick: () => {
              invoke("open_app", { id: view.id, webApp: app });
              closeMenu();
            },
          },
          icon(APPS[app].shapes),
          APPS[app].name,
        ),
      ),
    );
    if (focused) menu.querySelector(`[data-app="${focused}"]`)?.focus();
  }
  const box = button.getBoundingClientRect();
  const height = menu.offsetHeight;
  const below = box.bottom + 4 + height <= window.innerHeight - 8;
  menu.style.top = `${below ? box.bottom + 4 : Math.max(8, box.top - 4 - height)}px`;
  menu.style.left = `${Math.min(box.left, window.innerWidth - menu.offsetWidth - 8)}px`;
}

function menuKey(event) {
  const items = [...$("apps-menu").querySelectorAll("[role=menuitem]")];
  const at = items.indexOf(document.activeElement);
  const move = { ArrowDown: at + 1, ArrowUp: at < 0 ? items.length - 1 : at - 1, Home: 0, End: items.length - 1 }[event.key];
  if (move !== undefined) {
    event.preventDefault();
    items[(move + items.length) % items.length]?.focus();
  } else if (event.key === "Escape") {
    event.preventDefault();
    closeMenu({ focusButton: true });
  } else if (event.key === "Tab") {
    closeMenu({ focusButton: true });
  }
}

/** Syncs an account straight away, and says on its card what that did. */
async function syncNow(id) {
  if (syncing.has(id)) return;
  syncing.add(id);
  synced.delete(id);
  render();
  const [outcome] = await Promise.allSettled([
    invoke("sync_now", { id }),
    new Promise((done) => setTimeout(done, SYNCING_AT_LEAST)),
  ]);
  const at = new Date().toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
  if (outcome.status === "fulfilled") {
    const changes = outcome.value;
    synced.set(id, {
      text:
        changes === 0
          ? `Checked at ${at}. Everything was already up to date.`
          : `Synced ${changes} ${changes === 1 ? "change" : "changes"} at ${at}.`,
    });
  } else {
    synced.set(id, { text: `Couldn't sync at ${at}.`, error: errorText(outcome.reason) });
  }
  syncing.delete(id);
  $("announce").textContent = "";
  render();
  const result = synced.get(id);
  // Screen readers hear the outcome from a region that stays on the page,
  // since the cards are drawn again.
  $("announce").textContent = [result.text, result.error].filter(Boolean).join(" ");
}

/** The line under an account's buttons saying what Sync now did. An error
 * the card already shows isn't said twice. */
function syncedLine(view) {
  const result = synced.get(view.id);
  if (!result) return null;
  const error = result.error && result.error !== view.status.message ? ` ${result.error}` : "";
  return element("p", { class: result.error ? "error" : "hint" }, result.text + error);
}

function errorText(error) {
  return typeof error === "string" ? error : "Something went wrong. Try again.";
}

function card(view) {
  const [label, tone] = STATES[view.status.state] ?? STATES.starting;
  const status = view.status;
  const who = `${view.display_name} on ${view.server.replace(/^https?:\/\//, "")}`;
  const away = status.via === "tunnel" ? " Reaching it away from home." : "";
  return element(
    "article",
    { class: "card", "aria-labelledby": `name-${view.id}` },
    element(
      "div",
      { class: "card-head" },
      element("h2", { id: `name-${view.id}` }, view.name),
      element("span", { class: `state ${tone}` }, label),
    ),
    element("p", { class: "who" }, who + away),
    status.message && element("p", { class: tone === "bad" ? "error" : "hint" }, status.message),
    status.away && element("p", { class: "hint" }, status.away),
    status.paused_deletes > 0 &&
      element(
        "div",
        { class: "notice", role: "alert" },
        element(
          "p",
          {},
          `You deleted ${status.paused_deletes} items here, so Accordion is waiting before it ` +
            "deletes them in Accordion too. Nothing in Accordion was deleted.",
        ),
        element(
          "div",
          { class: "buttons" },
          element(
            "button",
            { type: "button", "data-key": `${view.id}:allow`, onclick: () => invoke("allow_deletes", { id: view.id }) },
            "Move them to Accordion's trash",
          ),
          element(
            "button",
            {
              type: "button",
              class: "secondary",
              "data-key": `${view.id}:bring-back`,
              onclick: () => invoke("bring_back", { id: view.id }),
            },
            "Bring them back here",
          ),
        ),
      ),
    status.notices.length > 0 &&
      element(
        "div",
        { class: "notice" },
        element("ul", {}, status.notices.map((notice) => element("li", {}, notice))),
        element(
          "button",
          {
            type: "button",
            class: "link",
            "data-key": `${view.id}:dismiss`,
            onclick: () => invoke("dismiss_notices", { id: view.id }),
          },
          "Dismiss",
        ),
      ),
    element(
      "div",
      { class: "buttons" },
      element(
        "button",
        { type: "button", "data-key": `${view.id}:open`, onclick: () => invoke("open_folder", { id: view.id }) },
        `Open in ${FILE_MANAGER}`,
      ),
      appsButton(view),
      element(
        "button",
        {
          type: "button",
          class: "secondary",
          "data-key": `${view.id}:sync`,
          // Not disabled, so keyboard focus stays on it.
          ...(syncing.has(view.id) ? { "aria-disabled": "true" } : {}),
          onclick: () => syncNow(view.id),
        },
        syncing.has(view.id) ? "Syncing…" : "Sync now",
      ),
      element("button", { type: "button", class: "quiet", "data-key": `${view.id}:rename`, onclick: () => showRename(view) }, "Rename"),
      element("button", { type: "button", class: "quiet", "data-key": `${view.id}:remove`, onclick: () => confirmRemove(view) }, "Remove"),
    ),
    syncedLine(view),
    status.recent.length > 0 &&
      element(
        "details",
        {
          ...(expanded.has(view.id) ? { open: "" } : {}),
          ontoggle: (event) => {
            if (event.target.open) expanded.add(view.id);
            else expanded.delete(view.id);
          },
        },
        element("summary", { "data-key": `${view.id}:recent` }, "Recent changes"),
        element("ul", { class: "recent" }, status.recent.map((line) => element("li", {}, line))),
      ),
  );
}

function render() {
  $("loading").hidden = true;
  const now = JSON.stringify([accounts, [...syncing], [...synced]]);
  if (now !== drawn) {
    drawn = now;
    // Keyboard focus stays on the same button, such as Sync now.
    const focused = document.activeElement?.closest("#accounts [data-key]")?.dataset.key;
    $("accounts").replaceChildren(...accounts.map(card));
    if (focused) $("accounts").querySelector(`[data-key="${CSS.escape(focused)}"]`)?.focus();
    if (menuFor) placeMenu();
  }
  const adding = !$("add").hidden || !$("waiting").hidden;
  $("add-another").hidden = accounts.length === 0 || adding;
  if (accounts.length === 0 && $("waiting").hidden) showAdd();
}

async function refresh() {
  accounts = await invoke("list");
  // On macOS, the note may offer Allow, which asks for the Mac's password.
  const note = await invoke("browser_note");
  $("browser-note-text").textContent = note?.text ?? "";
  $("browser-allow").hidden = !note?.allow;
  $("browser-note").hidden = !note;
  render();
}

async function showAdd() {
  const form = $("add");
  if (!form.hidden) return;
  form.hidden = false;
  $("add-another").hidden = true;
  $("add-cancel").hidden = accounts.length === 0;
  $("add-title").textContent =
    accounts.length === 0 ? "Add your Accordion server" : "Add another account";
  $("name").value = await invoke("suggested_name");
  updateNameHint();
  $("server").focus();
}

function hideAdd() {
  $("add").hidden = true;
  $("add").reset();
  $("add-error").textContent = "";
  setByCode(false);
  render();
}

function setByCode(on) {
  byCode = on;
  $("by-code").hidden = !on;
  $("add-submit").textContent = on ? "Add account" : "Sign in with your browser";
  $("toggle-code").textContent = on ? "Sign in with your browser instead" : "Paste a setup or code instead";
}

function updateNameHint() {
  const name = $("name").value.trim() || "Home";
  $("name-hint").textContent = MAC
    ? `Your files go in a folder named Accordion (${name}), in your home folder.`
    : `File Explorer shows it as Accordion (${name}).`;
}

const SIGN_IN_WAITING =
  "Your browser opened Accordion's sign-in page. Sign in there, then select Allow. " +
  "This window updates when you're done.";

/** Swaps the form for the card that waits for the browser. */
function showWaiting(text) {
  $("waiting-text").textContent = text;
  $("add").hidden = true;
  $("waiting").hidden = false;
}

/** Whether `text` is a setup an admin made for this computer, rather than
 * a code or a code's setup. */
function isBrowserSetup(text) {
  return /^accordion:add\?(.*&)?setup=/.test(text);
}

async function add(event) {
  event.preventDefault();
  if (busy) return;
  const server = $("server").value.trim();
  const name = $("name").value.trim();
  const code = $("code").value.trim();
  if (!byCode && !server) {
    $("add-error").textContent = "Enter your server's address, such as ourhome.dedyn.io.";
    $("server").focus();
    return;
  }
  if (byCode && !code) {
    $("add-error").textContent = "Paste the setup your admin sent you, or enter a code from Accordion.";
    $("code").focus();
    return;
  }
  busy = true;
  $("add-submit").disabled = true;
  $("add-error").textContent = "";
  try {
    if (byCode && isBrowserSetup(code)) {
      // A setup an admin made for this computer signs in through the browser.
      showWaiting(
        /[?&]welcome=/.test(code)
          ? "Your browser opened Accordion. Choose your password there, then select Allow. " +
              "This window updates when you're done."
          : SIGN_IN_WAITING,
      );
      await invoke("use_setup", { server, code, name });
    } else if (byCode) {
      await invoke("use_code", { server, code, name });
    } else {
      showWaiting(SIGN_IN_WAITING);
      await invoke("sign_in", { server, name });
    }
    $("waiting").hidden = true;
    accounts = await invoke("list");
    hideAdd();
  } catch (error) {
    $("waiting").hidden = true;
    $("add").hidden = false;
    $("add-error").textContent = errorText(error);
  } finally {
    busy = false;
    $("add-submit").disabled = false;
    await refresh();
  }
}

/** The folder an account named `name` has, as the window says it. */
function folderName(name) {
  return `Accordion (${name || "…"})`;
}

function showRename(view) {
  const dialog = $("rename-dialog");
  $("rename-title").textContent = `Rename ${view.name}`;
  $("rename-name").value = view.name;
  $("rename-error").textContent = "";
  updateRenameHint();
  dialog.dataset.id = view.id;
  dialog.showModal();
  $("rename-name").select();
}

function updateRenameHint() {
  const name = $("rename-name").value.trim();
  $("rename-hint").textContent = MAC
    ? `Its folder in your home folder is renamed ${folderName(name)} too.`
    : `Its folder is renamed ${folderName(name)} too, in File Explorer and in your user folder.`;
}

async function rename(event) {
  event.preventDefault();
  if (busy) return;
  const dialog = $("rename-dialog");
  const name = $("rename-name").value.trim();
  busy = true;
  $("rename-submit").disabled = true;
  $("rename-error").textContent = "";
  try {
    await invoke("rename", { id: dialog.dataset.id, name });
    dialog.close();
  } catch (error) {
    $("rename-error").textContent = errorText(error);
    $("rename-name").focus();
  } finally {
    busy = false;
    $("rename-submit").disabled = false;
    await refresh();
  }
}

function confirmRemove(view) {
  const dialog = $("remove-dialog");
  $("remove-title").textContent = `Remove ${view.name} from this computer?`;
  $("remove-body").textContent = MAC
    ? `This Mac stops syncing ${view.name} and signs out of it. The files stay in ` +
      `${view.folder} on this Mac, and in Accordion. Changes no longer sync either way.`
    : `This computer stops syncing ${view.name} and signs out of it. Files you kept on this ` +
      `computer stay in ${view.folder}. Files that are only in Accordion go from this computer, ` +
      "and stay in Accordion.";
  dialog.returnValue = "";
  dialog.onclose = async () => {
    if (dialog.returnValue !== "remove") return;
    try {
      await invoke("remove", { id: view.id });
    } catch (error) {
      window.alert(errorText(error));
    }
    await refresh();
  };
  dialog.showModal();
}

/** Whether a press on a dialog landed on the dimmed window around it. A
 * press on the dialog's own padding has the dialog as its target too, so
 * its box decides. */
function onBackdrop(dialog, event) {
  if (event.target !== dialog) return false;
  const box = dialog.getBoundingClientRect();
  return event.clientX < box.left || event.clientX > box.right || event.clientY < box.top || event.clientY > box.bottom;
}

// A click around a dialog closes it, as Cancel does, unless a rename is
// under way. The press must start outside too, so selecting the name and
// letting go past the dialog's edge doesn't close it.
for (const dialog of [$("rename-dialog"), $("remove-dialog")]) {
  let pressedOutside = false;
  dialog.addEventListener("pointerdown", (event) => (pressedOutside = onBackdrop(dialog, event)));
  dialog.addEventListener("click", (event) => {
    if (pressedOutside && onBackdrop(dialog, event) && !busy) dialog.close();
    pressedOutside = false;
  });
}

$("add").addEventListener("submit", add);
$("rename-form").addEventListener("submit", rename);
$("rename-name").addEventListener("input", updateRenameHint);
$("rename-cancel").addEventListener("click", () => $("rename-dialog").close());
$("add-cancel").addEventListener("click", hideAdd);
$("add-another").addEventListener("click", showAdd);
$("toggle-code").addEventListener("click", () => setByCode(!byCode));
$("name").addEventListener("input", updateNameHint);
$("stop-waiting").addEventListener("click", () => invoke("cancel_sign_in"));
$("browser-allow").addEventListener("click", async () => {
  $("browser-allow").disabled = true;
  try {
    await invoke("allow_browser");
  } catch (error) {
    window.alert(errorText(error));
  } finally {
    $("browser-allow").disabled = false;
    await refresh();
  }
});

if (MAC) {
  $("add-hint").textContent =
    "Your Drive files are kept on this Mac in a folder of their own, so it needs room for all of them.";
}

$("apps-menu").addEventListener("keydown", menuKey);
// A click anywhere else, scrolling, or resizing the window closes the menu.
document.addEventListener("pointerdown", (event) => {
  if (menuFor && !event.target.closest("#apps-menu, [aria-haspopup=menu]")) closeMenu();
});
window.addEventListener("scroll", () => closeMenu(), true);
window.addEventListener("resize", () => closeMenu());

invoke("version").then((version) => {
  $("version").textContent = `Version ${version}`;
});

listen("changed", refresh);
refresh();
