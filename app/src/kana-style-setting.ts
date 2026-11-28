// The 「ひらがなで書くのがふつうの語を、ひらがなにする」 checkbox. Saving goes
// through Rust, which writes config.toml; it applies from the next proofread.

import { invoke } from "@tauri-apps/api/core";
import { COMMAND, errorMessage, requireElement } from "./ipc";
import { afterSave, needsSave, shown, type KanaStyleState } from "./kana-style-choice";

const checkbox = requireElement<HTMLInputElement>("kana-style");
const errorBox = requireElement<HTMLElement>("kana-style-error");

let state: KanaStyleState = shown(true);

function render(next: KanaStyleState): void {
  state = next;
  checkbox.checked = next.checked;
  errorBox.hidden = next.error === null;
  errorBox.textContent = next.error ?? "";
}

export function showKanaStyle(enabled: boolean): void {
  render(shown(enabled));
}

async function choose(enabled: boolean): Promise<void> {
  if (!needsSave(state.saved, enabled)) {
    return;
  }
  const saved = state.saved;
  try {
    const value = await invoke<boolean>(COMMAND.settingsSetKanaStyle, { enabled });
    render(afterSave(saved, { ok: true, value }));
  } catch (error) {
    render(afterSave(saved, { ok: false, message: errorMessage(error) }));
  }
}

export function initKanaStyle(): void {
  checkbox.addEventListener("change", () => {
    void choose(checkbox.checked);
  });
}
