// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";

import { recordRequest, toggleAfterLoad, type ToggleState } from "./record-choice.ts";

/** Before the load: what index.html starts with. */
const LOADING: ToggleState = { shown: false, checked: false, disabled: true, problem: null };

test("Cmd+Enter sends the text and the checkbox as shown", () => {
  const shown = { ...LOADING, shown: true, disabled: false };
  assert.deepEqual(recordRequest("直した文", { ...shown, checked: true }), { gold: "直した文", record: true });
  assert.deepEqual(recordRequest("直した文", { ...shown, checked: false }), { gold: "直した文", record: false });
});

test("Cmd+Enter never asks to record while the checkbox is not shown", () => {
  assert.deepEqual(recordRequest("直した文", LOADING), { gold: "直した文", record: false });
  assert.deepEqual(recordRequest("直した文", { ...LOADING, checked: true, disabled: false }), {
    gold: "直した文",
    record: false,
  });
});

test("feedback enabled: the checkbox is shown with the saved state and becomes usable", () => {
  for (const checked of [true, false]) {
    assert.deepEqual(toggleAfterLoad({ ok: true, value: { enabled: true, checked } }), {
      shown: true,
      checked,
      disabled: false,
      problem: null,
    });
  }
});

test("feedback disabled: no checkbox and nothing recorded, whatever was saved", () => {
  assert.deepEqual(toggleAfterLoad({ ok: true, value: { enabled: false, checked: true } }), {
    shown: false,
    checked: false,
    disabled: true,
    problem: null,
  });
});

test("a failed load hides the checkbox, records nothing, and gives the reason without naming recording", () => {
  const state = toggleAfterLoad({ ok: false, message: "読めない" });
  assert.deepEqual(state, {
    shown: false,
    checked: false,
    disabled: true,
    problem: "編集欄の設定を読み込めませんでした。この文で置き換えることはできます。\n読めない",
  });
  assert.equal(state.problem?.includes("記録"), false);
});
