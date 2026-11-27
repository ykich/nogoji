// What the 「ライセンス」 window shows. Pure: runs under node --test.
// The text is built into the app (licenses.rs) and asked for once; the page
// is read-only, so nothing here writes anywhere.

import { askPort, errorMessage, type Outcome } from "./outcome.ts";

/** Shown in the page when the text could not be had from Rust. */
export const TEXT_UNAVAILABLE = "ライセンスの全文を読み込めませんでした。";

/** Shown in the page when Esc could not close the window. */
export const CLOSE_FAILED = "ウィンドウを閉じられませんでした。";

export type LicensesPage = { kind: "text"; text: string } | { kind: "error"; message: string };

/** `message`, with Rust's reason (or anything else thrown) on the next line. */
function withReason(message: string, error: unknown): string {
  const detail = errorMessage(error);
  return detail === "" ? message : `${message}\n${detail}`;
}

/** The message for text that could not be had. */
export function textMessage(error: unknown): string {
  return withReason(TEXT_UNAVAILABLE, error);
}

/** The message for an Esc that did not close the window. */
export function closeMessage(error: unknown): string {
  return withReason(CLOSE_FAILED, error);
}

export interface TextPorts {
  /** Rust's answer, checked here: only a string is shown. */
  load: () => Promise<Outcome<unknown>>;
  render: (page: LicensesPage) => void;
}

type LoadState = "idle" | "loading" | "shown";

/**
 * Asks for the text and renders it once. Later calls do nothing once it is
 * shown, or while it is being asked for; after a failure the next call asks
 * again. Each call resolves to whether the text is on the page now, so the
 * page can give it the keyboard.
 */
export function textLoader(ports: TextPorts): () => Promise<boolean> {
  let state: LoadState = "idle";
  return async () => {
    if (state !== "idle") {
      return state === "shown";
    }
    state = "loading";
    const result = await askPort(ports.load);
    if (result.ok && typeof result.value === "string") {
      state = "shown";
      ports.render({ kind: "text", text: result.value });
      return true;
    }
    state = "idle";
    const error = result.ok ? `unexpected answer: ${typeof result.value}` : result.error;
    ports.render({ kind: "error", message: textMessage(error) });
    return false;
  };
}

/** The keys that matter here, as in a KeyboardEvent. */
export interface KeyPress {
  key: string;
  repeat: boolean;
  ctrlKey: boolean;
  altKey: boolean;
  metaKey: boolean;
  shiftKey: boolean;
}

/** Esc on its own closes the window, as in settings. A held key counts once. */
export function closesWindow(press: KeyPress): boolean {
  return (
    press.key === "Escape" &&
    !press.repeat &&
    !press.ctrlKey &&
    !press.altKey &&
    !press.metaKey &&
    !press.shiftKey
  );
}
