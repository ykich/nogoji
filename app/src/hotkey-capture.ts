// Turns key events in the settings window into hotkey text. Pure: no DOM,
// so it runs under `node --test`.

import type { Os } from "./os.ts";

/** The parts of a `KeyboardEvent` this module reads. */
export interface KeyInput {
  code: string;
  ctrlKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
  metaKey: boolean;
  /** Auto-repeat of a held key. */
  repeat: boolean;
}

/**
 * Recording state: the most Ctrl / Option (Alt) / Shift / Cmd (Win) held at
 * the same time since the last real key (Caps Lock and Fn do not count).
 */
export interface Capture {
  readonly maxHeld: number;
}

export const START: Capture = { maxHeld: 0 };

/**
 * A combination of this many modifiers with no key arriving is reported.
 * One modifier pressed and released is a change of mind; and a hotkey
 * needs Ctrl / Option / Cmd plus possibly Shift, so a real attempt holds
 * at least two.
 */
const MIN_HELD_TO_REPORT = 2;

const SEPARATOR = "+";

/** `KeyboardEvent.code` values that are modifiers on their own. */
const MODIFIER_CODES: ReadonlySet<string> = new Set([
  "ControlLeft",
  "ControlRight",
  "AltLeft",
  "AltRight",
  "ShiftLeft",
  "ShiftRight",
  "MetaLeft",
  "MetaRight",
  "CapsLock",
  "Fn",
]);

/**
 * (flag, name sent to Rust, shown on macOS, shown on Windows), in display
 * order (the same on both). The names sent parse on every OS; Rust writes
 * config.toml with its own OS's names (Windows: Alt, Super). What is shown
 * follows `platform::os::hotkey`.
 */
const MODIFIERS: ReadonlyArray<[keyof Omit<KeyInput, "code">, string, string, string]> = [
  ["ctrlKey", "Ctrl", "⌃", "Ctrl+"],
  ["altKey", "Option", "⌥", "Alt+"],
  ["shiftKey", "Shift", "⇧", "Shift+"],
  ["metaKey", "Cmd", "⌘", "Win+"],
];

/** What the settings window says while it records a hotkey. */
export interface CaptureTexts {
  /** The guide while recording. */
  recording: string;
  /** The combination was taken before it reached the window. */
  nothingReceived: string;
}

const KEYS_ALLOWED = "ほかのキー（文字・数字・スペース・Tab・Enter・矢印・F キーなど）を同時に押してください。Esc でやめます。";
const NOTHING_RECEIVED_START = "キーを受け取れませんでした。";
const CHOOSE_ANOTHER = "別の組み合わせを選んでください。";

export const CAPTURE_TEXTS: Readonly<Record<Os, CaptureTexts>> = {
  mac: {
    recording: `Control / Option / Command のどれかと、${KEYS_ALLOWED}`,
    nothingReceived:
      `${NOTHING_RECEIVED_START}macOS かほかのアプリが、この組み合わせを先に使っている可能性があります` +
      `（システム設定 > キーボード > キーボードショートカット… で確かめられます）。${CHOOSE_ANOTHER}`,
  },
  windows: {
    recording: `Ctrl / Alt / Win のどれかと、${KEYS_ALLOWED}`,
    nothingReceived:
      `${NOTHING_RECEIVED_START}Windows かほかのアプリが、この組み合わせを先に使っている可能性があります。` +
      CHOOSE_ANOTHER,
  },
};

function isModifierOnly(input: KeyInput): boolean {
  return input.code === "" || MODIFIER_CODES.has(input.code);
}

function heldCount(input: KeyInput): number {
  return MODIFIERS.filter(([flag]) => input[flag]).length;
}

/**
 * Text sent to Rust: modifier names plus `KeyboardEvent.code` (the physical
 * key, e.g. "KeyX", "Space", "ArrowUp"; `key` would change with Option).
 * `null` while only modifiers are pressed. Rust validates the result.
 */
export function hotkeyText(input: KeyInput): string | null {
  if (isModifierOnly(input)) {
    return null;
  }
  const names = MODIFIERS.filter(([flag]) => input[flag]).map(([, name]) => name);
  return [...names, input.code].join(SEPARATOR);
}

/**
 * The modifiers held right now, for live feedback: "⌃⇧" on macOS,
 * "Ctrl+Shift+" on Windows.
 */
export function heldSymbols(input: KeyInput, os: Os): string {
  return MODIFIERS.filter(([flag]) => input[flag])
    .map(([, , mac, windows]) => (os === "windows" ? windows : mac))
    .join("");
}

export function afterKeyDown(capture: Capture, input: KeyInput): { capture: Capture; hotkey: string | null } {
  if (input.repeat) {
    return { capture, hotkey: null };
  }
  if (isModifierOnly(input)) {
    return { capture: { maxHeld: Math.max(capture.maxHeld, heldCount(input)) }, hotkey: null };
  }
  return { capture: START, hotkey: hotkeyText(input) };
}

/**
 * All modifiers released after at least `MIN_HELD_TO_REPORT` were held,
 * and no other key came in between: the key was taken before it reached
 * the window (typically by an OS or another app's shortcut). Reported once.
 */
export function afterKeyUp(capture: Capture, input: KeyInput): { capture: Capture; nothingReceived: boolean } {
  if (heldCount(input) > 0) {
    return { capture, nothingReceived: false };
  }
  return { capture: START, nothingReceived: capture.maxHeld >= MIN_HELD_TO_REPORT };
}

/** The window lost focus mid-combination (a system shortcut may have acted). */
export function afterBlur(capture: Capture): { capture: Capture; nothingReceived: boolean } {
  return { capture: START, nothingReceived: capture.maxHeld >= MIN_HELD_TO_REPORT };
}
