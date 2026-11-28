// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";

import { afterSave, needsSave, shown } from "./kana-style-choice.ts";

test("the checkbox shows the value config.toml holds, with no error", () => {
  assert.deepEqual(shown(true), { saved: true, checked: true, error: null });
  assert.deepEqual(shown(false), { saved: false, checked: false, error: null });
});

test("only a change from the saved value is sent to Rust", () => {
  assert.equal(needsSave(true, false), true);
  assert.equal(needsSave(false, true), true);
  assert.equal(needsSave(true, true), false);
  assert.equal(needsSave(false, false), false);
});

test("a save shows what Rust now holds", () => {
  assert.deepEqual(afterSave(true, { ok: true, value: false }), { saved: false, checked: false, error: null });
  assert.deepEqual(afterSave(false, { ok: true, value: true }), { saved: true, checked: true, error: null });
});

test("a failed save shows the old value again and the reason", () => {
  assert.deepEqual(afterSave(true, { ok: false, message: "設定を保存できませんでした。" }), {
    saved: true,
    checked: true,
    error: "設定を保存できませんでした。",
  });
});
