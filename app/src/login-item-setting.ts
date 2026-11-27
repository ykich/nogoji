// The 「ログイン時に起動する」 checkbox. Rust registers or removes the OS
// login item; nothing is saved in config.toml. The state is read from the
// OS each time the settings window opens. The order of loads and saves is
// handled by `loginItemController` (login-item-choice.ts).

import { invoke } from "@tauri-apps/api/core";
import { COMMAND, errorMessage, requireElement } from "./ipc";
import {
  loginItemController,
  type LoginItemBox,
  type LoginItemSetting,
  type Result,
} from "./login-item-choice";

const checkbox = requireElement<HTMLInputElement>("login-item");
const noteBox = requireElement<HTMLElement>("login-item-note");
const errorBox = requireElement<HTMLElement>("login-item-error");

function render(box: LoginItemBox): void {
  checkbox.checked = box.checked;
  checkbox.disabled = box.disabled;
  noteBox.hidden = box.note === null;
  noteBox.textContent = box.note ?? "";
  errorBox.hidden = box.error === null;
  errorBox.textContent = box.error ?? "";
}

async function call<T>(command: string, args?: Record<string, unknown>): Promise<Result<T>> {
  try {
    return { ok: true, value: await invoke<T>(command, args) };
  } catch (error) {
    return { ok: false, message: errorMessage(error) };
  }
}

const controller = loginItemController({
  load: () => call<LoginItemSetting>(COMMAND.settingsLoginItem),
  save: (enabled) => call<boolean>(COMMAND.settingsSetLoginItem, { enabled }),
  render,
});

/** Reads the OS state; called each time the window opens. Never throws. */
export function loadLoginItem(): Promise<void> {
  return controller.load();
}

export function initLoginItem(): void {
  checkbox.addEventListener("change", () => {
    void controller.choose(checkbox.checked);
  });
}
