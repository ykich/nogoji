// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";

import { recordRequest, toggleAfterLoad } from "./record-choice.ts";

test("Cmd+Enter sends the text and the checkbox as shown", () => {
  assert.deepEqual(recordRequest("直した文", true), { gold: "直した文", record: true });
  assert.deepEqual(recordRequest("直した文", false), { gold: "直した文", record: false });
});

test("a loaded state is shown and the checkbox becomes usable", () => {
  assert.deepEqual(toggleAfterLoad({ ok: true, value: true }), { checked: true, disabled: false, problem: null });
  assert.deepEqual(toggleAfterLoad({ ok: true, value: false }), { checked: false, disabled: false, problem: null });
});

test("a failed load leaves the checkbox unchecked but usable, with the reason", () => {
  assert.deepEqual(toggleAfterLoad({ ok: false, message: "読めない" }), {
    checked: false,
    disabled: false,
    problem: "「この修正を記録する」の設定を読み込めませんでした。チェックを外しています。\n読めない",
  });
});
