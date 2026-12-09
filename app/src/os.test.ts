// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";

import { KEY_LABELS, clipboardHistoryLines, needsInputPermission, osFrom } from "./os.ts";

/** WebView2 on Windows 11 (Edge 131). */
const WEBVIEW2 =
  "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36 Edg/131.0.0.0";
/** WKWebView on macOS (no Version/Safari part). */
const WKWEBVIEW = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)";
/** Playwright's "Desktop Safari", which the e2e tests use. */
const DESKTOP_SAFARI =
  "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15";

test("the OS comes from the user agent", () => {
  assert.equal(osFrom(WEBVIEW2), "windows");
  assert.equal(osFrom(WKWEBVIEW), "mac");
  assert.equal(osFrom(DESKTOP_SAFARI), "mac");
});

test("an unknown user agent counts as macOS", () => {
  assert.equal(osFrom(""), "mac");
  assert.equal(osFrom("Mozilla/5.0 (X11; Linux x86_64)"), "mac");
  // Only the word, not a part of another one.
  assert.equal(osFrom("WindowsPhoneLike/1.0"), "mac");
});

test("key labels: ⌘ on macOS, Ctrl on Windows", () => {
  assert.deepEqual(KEY_LABELS.mac, { confirm: "⌘Enter", edit: "⌘E", selectAll: "⌘A" });
  assert.deepEqual(KEY_LABELS.windows, { confirm: "Ctrl+Enter", edit: "Ctrl+E", selectAll: "Ctrl+A" });
});

test("only macOS asks for the permission to send keys", () => {
  assert.equal(needsInputPermission("mac"), true);
  assert.equal(needsInputPermission("windows"), false);
});

test("only Windows tells about the clipboard history", () => {
  assert.deepEqual(clipboardHistoryLines("mac"), []);
  assert.deepEqual(clipboardHistoryLines("windows"), [
    "nogoji は選んだ文章を Ctrl+C でコピーします。",
    "そのため文章は、クリップボードの履歴（Win+V）がオンなら、そこに残ります。",
    "クラウドのクリップボードがオンなら、ほかのデバイスにも送られます。",
  ]);
});

test("the clipboard-history lines are a fresh copy each time", () => {
  const lines = clipboardHistoryLines("windows");
  lines.pop();
  assert.equal(clipboardHistoryLines("windows").length, 3);
});
