// The 「このアプリについて」 section: the name and version (from the app
// config, through getVersion), and a button that asks Rust to show the
// 「ライセンス」 window. What is shown is decided in about-choice.ts.

import { getVersion } from "@tauri-apps/api/app";
import { invoke } from "@tauri-apps/api/core";
import { licensesShower, nameLine, type LicensesView } from "./about-choice";
import { COMMAND, requireElement } from "./ipc";
import { settle } from "./outcome";

const nameBox = requireElement<HTMLElement>("about-name");
const showButton = requireElement<HTMLButtonElement>("about-licenses");
const errorBox = requireElement<HTMLElement>("about-error");

function render(view: LicensesView): void {
  showButton.disabled = view.busy;
  errorBox.hidden = view.error === null;
  errorBox.textContent = view.error ?? "";
}

const showLicenses = licensesShower({
  show: () => settle(() => invoke<void>(COMMAND.settingsShowLicenses)),
  render,
});

/** A message from an earlier opening of the window goes when it is shown again. */
export function clearAboutError(): void {
  errorBox.hidden = true;
  errorBox.textContent = "";
}

/** Shows the version once; never throws (a failure is shown in the line). */
export async function initAbout(): Promise<void> {
  showButton.addEventListener("click", () => {
    void showLicenses();
  });
  nameBox.textContent = nameLine(await settle(getVersion));
}
