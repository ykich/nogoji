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
