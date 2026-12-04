// Light, dark, or the computer's own setting. The choice is kept in this
// window's storage, and this runs before the window first draws, so it
// never flashes the other one. The window's title bar follows it too.

const THEME_KEY = "accordion.appearance";
const darkQuery = window.matchMedia("(prefers-color-scheme: dark)");

function savedTheme() {
  try {
    const saved = localStorage.getItem(THEME_KEY);
    if (saved === "light" || saved === "dark") return saved;
  } catch {
    // Storage can be blocked. The window then follows the computer.
  }
  return "auto";
}

/** Shows `choice`'s colors, and marks its button as the one chosen. */
function showTheme(choice) {
  const shown = choice === "auto" ? (darkQuery.matches ? "dark" : "light") : choice;
  document.documentElement.dataset.theme = shown;
  for (const button of document.querySelectorAll("[data-theme-choice]")) {
    button.setAttribute("aria-pressed", String(button.dataset.themeChoice === choice));
  }
}

/** Sets the title bar, which is the system's, not the page's. */
function setTitleBar(choice) {
  const current = window.__TAURI__?.window?.getCurrentWindow?.();
  current?.setTheme(choice === "auto" ? null : choice).catch(() => {});
}

function chooseTheme(choice) {
  try {
    if (choice === "auto") localStorage.removeItem(THEME_KEY);
    else localStorage.setItem(THEME_KEY, choice);
  } catch {
    // Still applies until the window closes.
  }
  showTheme(choice);
  setTitleBar(choice);
}

showTheme(savedTheme());

// In Auto, the window changes when the computer does.
darkQuery.addEventListener("change", () => {
  if (savedTheme() === "auto") showTheme("auto");
});

document.addEventListener("DOMContentLoaded", () => {
  showTheme(savedTheme());
  setTitleBar(savedTheme());
  for (const button of document.querySelectorAll("[data-theme-choice]")) {
    button.addEventListener("click", () => chooseTheme(button.dataset.themeChoice));
  }
});
