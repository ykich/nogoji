// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";

import { keyAction, type KeyContext, type ProofreadKey } from "./proofread-keys.ts";

function press(key: string, extra: Partial<ProofreadKey> = {}): ProofreadKey {
  return { key, code: "", metaKey: false, isComposing: false, keyCode: 0, repeat: false, ...extra };
}

const RESULT: KeyContext = { editing: false, recordable: true };
const PROCESSING: KeyContext = { editing: false, recordable: false };
const EDITING: KeyContext = { editing: true, recordable: true };

test("Enter applies and Esc cancels outside the editor", () => {
  assert.equal(keyAction(RESULT, press("Enter")), "apply");
  assert.equal(keyAction(RESULT, press("Escape")), "cancel");
  assert.equal(keyAction(PROCESSING, press("Escape")), "cancel");
});

test("Cmd+E opens the editor only while a result is shown", () => {
  const cmdE = press("e", { code: "KeyE", metaKey: true });
  assert.equal(keyAction(RESULT, cmdE), "edit");
  assert.equal(keyAction(PROCESSING, cmdE), null);
  // Layout independent: the physical E key, whatever character it types.
  assert.equal(keyAction(RESULT, press("€", { code: "KeyE", metaKey: true })), "edit");
  assert.equal(keyAction(RESULT, press("e", { code: "KeyE" })), null, "plain E does nothing");
});

test("in the editor, Enter is a newline, Cmd+Enter records, Esc leaves", () => {
  assert.equal(keyAction(EDITING, press("Enter")), null);
  assert.equal(keyAction(EDITING, press("Enter", { metaKey: true })), "record");
  assert.equal(keyAction(EDITING, press("Escape")), "leave-editor");
  assert.equal(keyAction(EDITING, press("e", { code: "KeyE", metaKey: true })), null);
});

test("keys during IME composition are left to the IME", () => {
  for (const context of [RESULT, EDITING]) {
    assert.equal(keyAction(context, press("Enter", { isComposing: true })), null);
    assert.equal(keyAction(context, press("Enter", { metaKey: true, keyCode: 229 })), null);
    assert.equal(keyAction(context, press("Escape", { keyCode: 229 })), null);
  }
});

test("auto-repeat does nothing", () => {
  assert.equal(keyAction(RESULT, press("Enter", { repeat: true })), null);
  assert.equal(keyAction(EDITING, press("Enter", { metaKey: true, repeat: true })), null);
});
