import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { clearAboutError, initAbout } from "./about-setting";
import { CAPTURE_TEXTS, START, afterBlur, afterKeyDown, afterKeyUp, heldSymbols, type Capture } from "./hotkey-capture";
import { COMMAND, EVENT, errorMessage, requireElement, type HotkeySetting, type Settings } from "./ipc";
import { initKanaStyle, showKanaStyle } from "./kana-style-setting";
import { LOGIN_TEXTS } from "./login-item-choice";
import { initLoginItem, loadLoginItem } from "./login-item-setting";
import { cpuLine } from "./onboarding-choice";
import { KEY_LABELS, clipboardHistoryLines, osFrom } from "./os";
import { initSelectAll, showSelectAll } from "./select-all-setting";
import { initStrength, showStrength } from "./strength-setting";
import { initUserWords, loadUserWords } from "./user-words-setting";

const OS = osFrom(navigator.userAgent);
const GUIDE_IDLE = "「変更」を押してから、新しい組み合わせを押します。";
const GUIDE_RECORDING = CAPTURE_TEXTS[OS].recording;
const RECORDING_PLACEHOLDER = "キーを押してください…";
const NOTHING_RECEIVED = CAPTURE_TEXTS[OS].nothingReceived;

const display = requireElement<HTMLOutputElement>("hotkey-current");
const recordButton = requireElement<HTMLButtonElement>("hotkey-record");
const guide = requireElement<HTMLElement>("hotkey-guide");
const errorBox = requireElement<HTMLElement>("hotkey-error");
const gpuNote = requireElement<HTMLElement>("gpu-note");

let current: HotkeySetting | null = null;
let recording = false;
let capture: Capture = START;

function showError(message: string | null): void {
  errorBox.hidden = message === null;
  errorBox.textContent = message ?? "";
}

function render(): void {
  display.classList.toggle("recording", recording);
  display.textContent = recording ? RECORDING_PLACEHOLDER : (current?.label ?? "");
  recordButton.textContent = recording ? "やめる" : "変更";
  guide.textContent = recording ? GUIDE_RECORDING : GUIDE_IDLE;
}

function setRecording(next: boolean): void {
  recording = next;
  capture = START;
  render();
}

async function saveHotkey(hotkey: string): Promise<void> {
  // Stop recording before waiting, so another key cannot start a second save.
  setRecording(false);
  try {
    current = await invoke<HotkeySetting>(COMMAND.settingsSetHotkey, { hotkey });
    showError(null);
  } catch (error) {
    // The previous shortcut stays active; Rust already rolled back.
    showError(errorMessage(error));
  }
  render();
}

function closeWindow(): void {
  invoke(COMMAND.settingsClose).catch((error: unknown) => showError(errorMessage(error)));
}

function onKeyDown(event: KeyboardEvent): void {
  if (event.repeat) {
    return;
  }
  const plainEscape =
    event.key === "Escape" && !event.ctrlKey && !event.altKey && !event.metaKey && !event.shiftKey;
  if (!recording) {
    if (plainEscape) {
      event.preventDefault();
      closeWindow();
    }
    return;
  }
  // Also keeps Tab / Enter / Space from moving focus or pressing buttons.
  event.preventDefault();
  if (plainEscape) {
    setRecording(false);
    return;
  }
  const next = afterKeyDown(capture, event);
  capture = next.capture;
  if (next.hotkey === null) {
    // Only modifiers so far: show them while the user looks for the key.
    display.textContent = `${heldSymbols(event, OS)}…`;
    return;
  }
  void saveHotkey(next.hotkey);
}

/** Modifiers released and no key came: say so instead of staying silent. */
function onKeyUp(event: KeyboardEvent): void {
  if (!recording) {
    return;
  }
  const next = afterKeyUp(capture, event);
  capture = next.capture;
  if (next.nothingReceived) {
    showError(NOTHING_RECEIVED);
    render();
  } else if (capture.maxHeld > 0) {
    const held = heldSymbols(event, OS);
    display.textContent = held === "" ? RECORDING_PLACEHOLDER : `${held}…`;
  }
}

/** The window lost focus mid-combination (a system shortcut may have acted). */
function onBlur(): void {
  if (!recording) {
    return;
  }
  if (afterBlur(capture).nothingReceived) {
    showError(NOTHING_RECEIVED);
    setRecording(false);
  }
  capture = START;
}

async function load(): Promise<void> {
  const settings = await invoke<Settings>(COMMAND.settingsGet);
  current = settings.hotkey;
  showStrength(settings.strength);
  showSelectAll(settings.select_all_when_empty);
  showKanaStyle(settings.kana_style);
  // Q129: on the CPU (no GPU on Windows, or turned off in config.toml),
  // say why a correction is slow.
  const line = cpuLine(settings);
  gpuNote.hidden = line === null;
  gpuNote.textContent = line ?? "";
  setRecording(false);
  // Both show their own errors in their sections; neither throws.
  await Promise.all([loadLoginItem(), loadUserWords()]);
}

async function start(): Promise<void> {
  // settings.html has the macOS words; the same places with this OS's words.
  requireElement<HTMLElement>("select-all-key").textContent = KEY_LABELS[OS].selectAll;
  requireElement<HTMLElement>("login-item-label").textContent = LOGIN_TEXTS[OS].label;
  requireElement<HTMLElement>("login-item-what").textContent = LOGIN_TEXTS[OS].note;
  // Q135: Windows only; the copy of the selection stays in Win+V.
  const historyNote = requireElement<HTMLElement>("clipboard-history-note");
  historyNote.textContent = clipboardHistoryLines(OS).join("");
  historyNote.hidden = historyNote.textContent === "";
  window.addEventListener("keydown", onKeyDown);
  initStrength();
  initSelectAll();
  initKanaStyle();
  initLoginItem();
  initUserWords();
  // Shows its own error in its line; never throws.
  void initAbout();
  // words.txt may have been edited by hand while the window was in the back.
  window.addEventListener("focus", () => {
    void loadUserWords();
  });
  window.addEventListener("keyup", onKeyUp);
  window.addEventListener("blur", onBlur);
  recordButton.addEventListener("click", () => {
    showError(null);
    setRecording(!recording);
    recordButton.blur();
  });
  // Rust emits this every time the window is shown again.
  await listen(EVENT.settingsOpened, () => {
    showError(null);
    clearAboutError();
    load().catch((error: unknown) => showError(errorMessage(error)));
  });
  await load();
}

start().catch((error: unknown) => showError(errorMessage(error)));
