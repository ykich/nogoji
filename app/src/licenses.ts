// The 「ライセンス」 window: the license notices in a read-only <pre>. The
// text can be selected and copied (Cmd+A / Cmd+C through the app's edit
// menu) but not edited. Esc closes (hides) the window. What is shown is
// decided in licenses-choice.ts.

import { invoke } from "@tauri-apps/api/core";
import { COMMAND, requireElement } from "./ipc";
import { closeMessage, closesWindow, textLoader, type LicensesPage } from "./licenses-choice";
import { settle } from "./outcome";

const textBox = requireElement<HTMLPreElement>("licenses-text");
const errorBox = requireElement<HTMLElement>("licenses-error");

function showError(message: string | null): void {
  errorBox.hidden = message === null;
  errorBox.textContent = message ?? "";
}

function render(page: LicensesPage): void {
  if (page.kind === "error") {
    showError(page.message);
    return;
  }
  showError(null);
  // Set once (textLoader never renders the text twice): it is large, so it
  // is laid out this one time only.
  textBox.textContent = page.text;
  textBox.hidden = false;
}

const loadText = textLoader({
  load: () => settle(() => invoke<unknown>(COMMAND.licensesText)),
  render,
});

/**
 * Loads the text if it is not there yet, then gives it the keyboard, so
 * Space / PageDown scroll and Cmd+A selects it without a click first.
 */
async function showText(): Promise<void> {
  if (await loadText()) {
    textBox.focus({ preventScroll: true });
  }
}

async function closeWindow(): Promise<void> {
  showError(null);
  const result = await settle(() => invoke<void>(COMMAND.licensesClose));
  if (!result.ok) {
    showError(closeMessage(result.error));
  }
}

window.addEventListener("keydown", (event) => {
  if (closesWindow(event)) {
    event.preventDefault();
    void closeWindow();
  }
});
// Rust creates the window on the first press of the button, so the page
// loads then. Each time the window gets focus again the text gets the
// keyboard (and, after a failure, is asked for again).
window.addEventListener("focus", () => {
  void showText();
});
void showText();
