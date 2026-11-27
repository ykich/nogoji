// What a key press means in the proofread window. Pure: runs under node --test.

export interface ProofreadKey {
  key: string;
  code: string;
  metaKey: boolean;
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
/** ⌘E opens the editor; the physical key, so any layout works. */
const EDIT_KEY_CODE = "KeyE";

/**
 * `null`: leave the key alone (typing in the editor, IME, auto-repeat).
 * In the editor Enter stays a newline, so confirming an IME conversion can
 * never confirm by accident; ⌘Enter confirms (records if checked).
 */
export function keyAction(context: KeyContext, input: ProofreadKey): KeyAction | null {
  if (input.isComposing || input.keyCode === IME_PROCESS_KEY_CODE || input.repeat) {
    return null;
  }
  if (context.editing) {
    if (input.key === "Escape") return "leave-editor";
    if (input.key === "Enter" && input.metaKey) return "record";
    return null;
  }
  if (context.recordable && input.metaKey && input.code === EDIT_KEY_CODE) return "edit";
  if (input.key === "Enter") return "apply";
  if (input.key === "Escape") return "cancel";
  return null;
}
