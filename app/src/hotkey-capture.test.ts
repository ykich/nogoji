// Run with `pnpm test` (node --test; Node runs TypeScript directly).
import assert from "node:assert/strict";
import { test } from "node:test";

import {
  CAPTURE_TEXTS,
  START,
  afterBlur,
  afterKeyDown,
  afterKeyUp,
  heldSymbols,
  hotkeyText,
  type Capture,
  type KeyInput,
} from "./hotkey-capture.ts";

type Mods = Partial<Omit<KeyInput, "code">>;

function key(code: string, mods: Mods = {}): KeyInput {
  return { code, ctrlKey: false, altKey: false, shiftKey: false, metaKey: false, repeat: false, ...mods };
}

/** Feeds key-downs; returns the capture and the last hotkey (if any). */
function press(...inputs: KeyInput[]): { capture: Capture; hotkey: string | null } {
  return inputs.reduce<{ capture: Capture; hotkey: string | null }>(
    (state, input) => afterKeyDown(state.capture, input),
    { capture: START, hotkey: null },
  );
}

const CTRL = key("ControlLeft", { ctrlKey: true });
const CTRL_SHIFT = key("ShiftLeft", { ctrlKey: true, shiftKey: true });

test("modifier names plus the physical key code", () => {
  assert.equal(hotkeyText(key("Space", { ctrlKey: true, shiftKey: true })), "Ctrl+Shift+Space");
  assert.equal(hotkeyText(key("KeyX", { ctrlKey: true, altKey: true })), "Ctrl+Option+KeyX");
  assert.equal(hotkeyText(key("Tab", { altKey: true })), "Option+Tab");
  assert.equal(hotkeyText(key("Enter", { metaKey: true })), "Cmd+Enter");
  assert.equal(hotkeyText(key("ArrowUp", { ctrlKey: true })), "Ctrl+ArrowUp");
  assert.equal(hotkeyText(key("F5")), "F5");
});

test("a modifier key on its own is not a hotkey yet", () => {
  for (const code of ["ControlLeft", "ShiftRight", "AltLeft", "MetaRight", "CapsLock", "Fn", ""]) {
    assert.equal(hotkeyText(key(code, { ctrlKey: true })), null, code);
  }
});

test("held modifiers are shown as symbols in macOS order", () => {
  assert.equal(heldSymbols(key("ShiftLeft", { shiftKey: true, ctrlKey: true }), "mac"), "⌃⇧");
  assert.equal(heldSymbols(key("MetaLeft", { metaKey: true, altKey: true }), "mac"), "⌥⌘");
  assert.equal(heldSymbols(key("ShiftLeft"), "mac"), "");
});

test("on Windows held modifiers are written out, as the hotkey label is", () => {
  assert.equal(heldSymbols(key("ShiftLeft", { shiftKey: true, ctrlKey: true }), "windows"), "Ctrl+Shift+");
  assert.equal(heldSymbols(key("AltLeft", { ctrlKey: true, altKey: true }), "windows"), "Ctrl+Alt+");
  assert.equal(heldSymbols(key("MetaLeft", { metaKey: true }), "windows"), "Win+");
  assert.equal(heldSymbols(key("ShiftLeft"), "windows"), "");
});

test("the names sent to Rust are the same on every OS", () => {
  // Only what is shown differs; config.toml keeps one form.
  assert.equal(hotkeyText(key("KeyX", { ctrlKey: true, altKey: true })), "Ctrl+Option+KeyX");
});

test("the recording texts name each OS's own keys and settings", () => {
  assert.equal(
    CAPTURE_TEXTS.mac.recording,
    "Control / Option / Command のどれかと、ほかのキー（文字・数字・スペース・Tab・Enter・矢印・F キーなど）を同時に押してください。Esc でやめます。",
  );
  assert.equal(
    CAPTURE_TEXTS.mac.nothingReceived,
    "キーを受け取れませんでした。macOS かほかのアプリが、この組み合わせを先に使っている可能性があります" +
      "（システム設定 > キーボード > キーボードショートカット… で確かめられます）。別の組み合わせを選んでください。",
  );
  assert.equal(
    CAPTURE_TEXTS.windows.recording,
    "Ctrl / Alt / Win のどれかと、ほかのキー（文字・数字・スペース・Tab・Enter・矢印・F キーなど）を同時に押してください。Esc でやめます。",
  );
  assert.equal(
    CAPTURE_TEXTS.windows.nothingReceived,
    "キーを受け取れませんでした。Windows かほかのアプリが、この組み合わせを先に使っている可能性があります。別の組み合わせを選んでください。",
  );
  for (const text of Object.values(CAPTURE_TEXTS.windows)) {
    for (const mac of ["Option", "Command", "macOS", "システム設定", "⌘", "⌥"]) {
      assert.equal(text.includes(mac), false, `${mac} in ${text}`);
    }
  }
});

test("a key that arrives is captured and nothing is reported afterwards", () => {
  const state = press(CTRL, CTRL_SHIFT, key("Space", { ctrlKey: true, shiftKey: true }));
  assert.equal(state.hotkey, "Ctrl+Shift+Space");
  assert.equal(afterKeyUp(state.capture, key("ControlLeft")).nothingReceived, false);
});

test("two modifiers released with no other key: the key never arrived", () => {
  // e.g. macOS uses Ctrl+Shift+Space itself, so only Ctrl and Shift reach the page.
  const { capture } = press(CTRL, CTRL_SHIFT);
  const partly = afterKeyUp(capture, key("ShiftLeft", { ctrlKey: true }));
  assert.equal(partly.nothingReceived, false, "Ctrl is still held");
  const released = afterKeyUp(partly.capture, key("ControlLeft"));
  assert.equal(released.nothingReceived, true);
  assert.equal(afterKeyUp(released.capture, key("ControlLeft")).nothingReceived, false, "reported once");
});

test("one modifier pressed and released is just a change of mind", () => {
  const { capture } = press(CTRL);
  assert.equal(afterKeyUp(capture, key("ControlLeft")).nothingReceived, false);
});

test("Caps Lock and Fn do not count as held modifiers", () => {
  // macOS sends Caps Lock down and up on separate presses.
  const { capture } = press(key("CapsLock"), key("Fn"));
  assert.equal(capture.maxHeld, 0);
  assert.equal(afterKeyUp(capture, key("KeyA")).nothingReceived, false);
});

test("auto-repeated key-downs are ignored", () => {
  const { capture } = press(CTRL, key("KeyK", { ctrlKey: true, repeat: true }));
  assert.equal(afterKeyDown(capture, key("KeyK", { ctrlKey: true, repeat: true })).hotkey, null);
  assert.equal(capture.maxHeld, 1);
});

test("with Cmd held, the missing key-up of the letter causes no report", () => {
  // macOS sends no key-up for K while Cmd is down; only Cmd's key-up comes.
  const state = press(key("MetaLeft", { metaKey: true }), key("ShiftLeft", { metaKey: true, shiftKey: true }),
    key("KeyK", { metaKey: true, shiftKey: true }));
  assert.equal(state.hotkey, "Shift+Cmd+KeyK");
  assert.equal(afterKeyUp(state.capture, key("MetaLeft")).nothingReceived, false);
});

test("losing focus mid-combination reports only for two or more modifiers", () => {
  assert.equal(afterBlur(press(CTRL, CTRL_SHIFT).capture).nothingReceived, true);
  assert.equal(afterBlur(press(CTRL).capture).nothingReceived, false);
  assert.equal(afterBlur(START).nothingReceived, false);
});

test("a key-up without a modifier press first is not reported", () => {
  assert.equal(afterKeyUp(START, key("KeyA")).nothingReceived, false);
});
