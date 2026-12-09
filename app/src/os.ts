// Which OS the page runs on, and the key names that differ by OS. Pure:
// runs under node --test. The pages call `osFrom(navigator.userAgent)` once;
// the other modules take the result as a parameter, so tests name both OSes
// whatever machine they run on.

export type Os = "mac" | "windows";

/**
 * WebView2 (Windows) reports "Windows NT 10.0" in its user agent; WKWebView
 * (macOS) and the e2e WebKit report "Macintosh". Anything else is treated
 * as macOS, the OS the app was first built for.
 * Relies on the WebView's default user agent: if tauri.conf.json ever sets
 * a `userAgent` override, Windows would be taken for macOS.
 */
export function osFrom(userAgent: string): Os {
  return /\bWindows\b/.test(userAgent) ? "windows" : "mac";
}

/** Shortcuts as the page names them. */
export interface KeyLabels {
  /** Confirms the 「手で修正する」 editor. */
  confirm: string;
  /** Opens the editor. */
  edit: string;
  /** Selects all; what nogoji sends for 「全文を修正する」. */
  selectAll: string;
}

export const KEY_LABELS: Readonly<Record<Os, KeyLabels>> = {
  mac: { confirm: "⌘Enter", edit: "⌘E", selectAll: "⌘A" },
  windows: { confirm: "Ctrl+Enter", edit: "Ctrl+E", selectAll: "Ctrl+A" },
};

/**
 * Whether the OS asks the user to allow nogoji to send keys (macOS: the
 * Accessibility permission). Windows has no such permission.
 */
export function needsInputPermission(os: Os): boolean {
  return os === "mac";
}

/**
 * Q135: on Windows, nogoji copies the selection with Ctrl+C, so Windows
 * records it in the clipboard history (Win+V), and in the cloud clipboard
 * when that is on. nogoji's own writes are kept out of both; the copy is
 * not. nogoji does not delete history entries; it only says so. On macOS
 * the copy can reach Universal Clipboard (and Spotlight's opt-in history);
 * the README says so, and the windows show nothing (the user's choice).
 */
const CLIPBOARD_HISTORY_LINES: readonly string[] = [
  "nogoji は選んだ文章を Ctrl+C でコピーします。",
  "そのため文章は、クリップボードの履歴（Win+V）がオンなら、そこに残ります。",
  "クラウドのクリップボードがオンなら、ほかのデバイスにも送られます。",
];

/** One sentence per line; empty where the OS keeps no clipboard history. */
export function clipboardHistoryLines(os: Os): string[] {
  return os === "windows" ? [...CLIPBOARD_HISTORY_LINES] : [];
}
