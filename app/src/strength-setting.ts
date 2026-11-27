// The 修正の強さ choice in the settings window. Saving goes through Rust,
// which validates the value, writes config.toml and tells the worker.

import { invoke } from "@tauri-apps/api/core";
import { COMMAND, errorMessage, requireElement, type Strength } from "./ipc";

const errorBox = requireElement<HTMLElement>("strength-error");

/** The value config.toml holds; restored if saving fails. */
let saved: Strength | null = null;

function radios(): HTMLInputElement[] {
  return Array.from(document.querySelectorAll<HTMLInputElement>('input[name="strength"]'));
}

function showError(message: string | null): void {
  errorBox.hidden = message === null;
  errorBox.textContent = message ?? "";
}

/** Checks the radio button of `strength` (from `settings_get`). */
export function showStrength(strength: Strength): void {
  saved = strength;
  for (const radio of radios()) {
    radio.checked = radio.value === strength;
  }
  showError(null);
}

function isStrength(value: string): value is Strength {
  return value === "conservative" || value === "strong";
}

async function choose(value: string): Promise<void> {
  if (!isStrength(value) || value === saved) {
    return;
  }
  try {
    const stored = await invoke<string>(COMMAND.settingsSetStrength, { strength: value });
    if (isStrength(stored)) {
      showStrength(stored);
    }
  } catch (error) {
    // Rust kept the old value; show it again.
    if (saved !== null) {
      showStrength(saved);
    }
    showError(errorMessage(error));
  }
}

export function initStrength(): void {
  for (const radio of radios()) {
    radio.addEventListener("change", () => {
      void choose(radio.value);
    });
  }
}
