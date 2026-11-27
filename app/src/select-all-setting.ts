// The 「何も選んでいないときは、入力欄の全文を修正する」 checkbox. Saving goes
// through Rust, which writes config.toml; it applies from the next press.

import { invoke } from "@tauri-apps/api/core";
import { COMMAND, errorMessage, requireElement } from "./ipc";

const checkbox = requireElement<HTMLInputElement>("select-all");
const errorBox = requireElement<HTMLElement>("select-all-error");

/** The value config.toml holds; restored if saving fails. */
let saved = false;

function showError(message: string | null): void {
  errorBox.hidden = message === null;
  errorBox.textContent = message ?? "";
}

export function showSelectAll(enabled: boolean): void {
  saved = enabled;
  checkbox.checked = enabled;
  showError(null);
}

async function choose(enabled: boolean): Promise<void> {
  if (enabled === saved) {
    return;
  }
  try {
    showSelectAll(await invoke<boolean>(COMMAND.settingsSetSelectAll, { enabled }));
  } catch (error) {
    // Rust kept the old value; show it again.
    showSelectAll(saved);
    showError(errorMessage(error));
  }
}

export function initSelectAll(): void {
  checkbox.addEventListener("change", () => {
    void choose(checkbox.checked);
  });
}
