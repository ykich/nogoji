// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";

import { keyAction, type KeyContext, type ProofreadKey } from "./proofread-keys.ts";

function press(key: string, extra: Partial<ProofreadKey> = {}): ProofreadKey {
  return {
    key,
    code: "",
    metaKey: false,
    ctrlKey: false,
    altKey: false,
    isComposing: false,
    keyCode: 0,
    repeat: false,
    ...extra,
  };
}

const RESULT: KeyContext = { editing: false, recordable: true };
const PROCESSING: KeyContext = { editing: false, recordable: false };
const EDITING: KeyContext = { editing: true, recordable: true };

test("Enter applies and Esc cancels outside the editor", () => {
  assert.equal(keyAction(RESULT, press("Enter"), "mac"), "apply");
  assert.equal(keyAction(RESULT, press("Escape"), "mac"), "cancel");
  assert.equal(keyAction(PROCESSING, press("Escape"), "mac"), "cancel");
});

test("Cmd+E opens the editor only while a result is shown", () => {
  const cmdE = press("e", { code: "KeyE", metaKey: true });
  assert.equal(keyAction(RESULT, cmdE, "mac"), "edit");
  assert.equal(keyAction(PROCESSING, cmdE, "mac"), null);
  // Layout independent: the physical E key, whatever character it types.
  assert.equal(keyAction(RESULT, press("€", { code: "KeyE", metaKey: true }), "mac"), "edit");
  assert.equal(keyAction(RESULT, press("e", { code: "KeyE" }), "mac"), null, "plain E does nothing");
});

test("in the editor, Enter is a newline, Cmd+Enter records, Esc leaves", () => {
  assert.equal(keyAction(EDITING, press("Enter"), "mac"), null);
  assert.equal(keyAction(EDITING, press("Enter", { metaKey: true }), "mac"), "record");
  assert.equal(keyAction(EDITING, press("Escape"), "mac"), "leave-editor");
  assert.equal(keyAction(EDITING, press("e", { code: "KeyE", metaKey: true }), "mac"), null);
});

test("keys during IME composition are left to the IME", () => {
  for (const context of [RESULT, EDITING]) {
    assert.equal(keyAction(context, press("Enter", { isComposing: true }), "mac"), null);
    assert.equal(keyAction(context, press("Enter", { metaKey: true, keyCode: 229 }), "mac"), null);
    assert.equal(keyAction(context, press("Escape", { keyCode: 229 }), "mac"), null);
  }
});

test("auto-repeat does nothing", () => {
  assert.equal(keyAction(RESULT, press("Enter", { repeat: true }), "mac"), null);
  assert.equal(keyAction(EDITING, press("Enter", { metaKey: true, repeat: true }), "mac"), null);
});

test("on Windows Ctrl+E opens the editor and Ctrl+Enter confirms; the Win key does nothing", () => {
  const ctrlE = press("e", { code: "KeyE", ctrlKey: true });
  assert.equal(keyAction(RESULT, ctrlE, "windows"), "edit");
  assert.equal(keyAction(PROCESSING, ctrlE, "windows"), null);
  assert.equal(keyAction(RESULT, press("e", { code: "KeyE", metaKey: true }), "windows"), null);
  assert.equal(keyAction(EDITING, press("Enter", { ctrlKey: true }), "windows"), "record");
  assert.equal(keyAction(EDITING, press("Enter", { metaKey: true }), "windows"), null);
  assert.equal(keyAction(EDITING, press("Enter"), "windows"), null);
  assert.equal(keyAction(EDITING, press("Escape"), "windows"), "leave-editor");
  assert.equal(keyAction(RESULT, press("Enter"), "windows"), "apply");
  assert.equal(keyAction(RESULT, press("Escape"), "windows"), "cancel");
});

test("on Windows Ctrl+Alt (AltGr on some layouts) is typing, not a shortcut", () => {
  assert.equal(keyAction(EDITING, press("Enter", { ctrlKey: true, altKey: true }), "windows"), null);
  assert.equal(keyAction(RESULT, press("€", { code: "KeyE", ctrlKey: true, altKey: true }), "windows"), null);
});

test("on macOS Ctrl is not ⌘", () => {
  assert.equal(keyAction(EDITING, press("Enter", { ctrlKey: true }), "mac"), null);
  assert.equal(keyAction(RESULT, press("e", { code: "KeyE", ctrlKey: true }), "mac"), null);
});

test("on Windows IME and auto-repeat are left alone too", () => {
  assert.equal(keyAction(EDITING, press("Enter", { ctrlKey: true, isComposing: true }), "windows"), null);
  assert.equal(keyAction(EDITING, press("Enter", { ctrlKey: true, keyCode: 229 }), "windows"), null);
  assert.equal(keyAction(EDITING, press("Enter", { ctrlKey: true, repeat: true }), "windows"), null);
});
