// Turns key events in the settings window into hotkey text. Pure: no DOM,
// so it runs under `node --test`.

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
 * Recording state: the most Ctrl / Option / Shift / Cmd held at the same
 * time since the last real key (Caps Lock and Fn do not count).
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

/** (flag, name sent to Rust, symbol shown), in macOS display order. */
const MODIFIERS: ReadonlyArray<[keyof Omit<KeyInput, "code">, string, string]> = [
  ["ctrlKey", "Ctrl", "⌃"],
  ["altKey", "Option", "⌥"],
  ["shiftKey", "Shift", "⇧"],
  ["metaKey", "Cmd", "⌘"],
];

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

/** The modifiers held right now, e.g. "⌃⇧", for live feedback. */
export function heldSymbols(input: KeyInput): string {
  return MODIFIERS.filter(([flag]) => input[flag])
    .map(([, , symbol]) => symbol)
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
 * the window (typically by a macOS or another app's shortcut). Reported once.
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
