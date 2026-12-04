// What a key press means in the proofread window. Pure: runs under node --test.

import type { Os } from "./os.ts";

export interface ProofreadKey {
  key: string;
  code: string;
  metaKey: boolean;
  ctrlKey: boolean;
  altKey: boolean;
  isComposing: boolean;
  keyCode: number;
  repeat: boolean;
}

export interface KeyContext {
  /** The 「手で修正する」 editor is open. */
  editing: boolean;
  /** A result (or 「修正なし」) is shown, so the editor can be opened. */
  recordable: boolean;
}

export type KeyAction = "apply" | "cancel" | "edit" | "record" | "leave-editor";

/** `keyCode` WebKit reports for keys consumed by the IME. */
const IME_PROCESS_KEY_CODE = 229;
/** ⌘E (Windows: Ctrl+E) opens the editor; the physical key, so any layout works. */
const EDIT_KEY_CODE = "KeyE";

/**
 * The modifier of the editor's shortcuts is held: ⌘ on macOS, Ctrl on
 * Windows (where the OS takes the Win key). Ctrl with Alt is AltGr on some
 * layouts, which types a character, so it does not count.
 */
function shortcutHeld(input: ProofreadKey, os: Os): boolean {
  return os === "windows" ? input.ctrlKey && !input.altKey : input.metaKey;
}

/**
 * `null`: leave the key alone (typing in the editor, IME, auto-repeat).
 * In the editor Enter stays a newline, so confirming an IME conversion can
 * never confirm by accident; ⌘Enter (Windows: Ctrl+Enter) confirms (records
 * if checked).
 */
export function keyAction(context: KeyContext, input: ProofreadKey, os: Os): KeyAction | null {
  if (input.isComposing || input.keyCode === IME_PROCESS_KEY_CODE || input.repeat) {
    return null;
  }
  if (context.editing) {
    if (input.key === "Escape") return "leave-editor";
    if (input.key === "Enter" && shortcutHeld(input, os)) return "record";
    return null;
  }
  if (context.recordable && shortcutHeld(input, os) && input.code === EDIT_KEY_CODE) return "edit";
  if (input.key === "Enter") return "apply";
  if (input.key === "Escape") return "cancel";
  return null;
}
