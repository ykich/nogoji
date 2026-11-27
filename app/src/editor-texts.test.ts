// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";

import { editorTexts } from "./editor-texts.ts";

test("checked: the editor says the correction is recorded first", () => {
  assert.deepEqual(editorTexts(true), {
    guide: "右側（修正後）の文を、正しい文に修正してください。記録してから、この文で置き換えます。",
    hint: "⌘Enter: 記録して置き換える　Esc: 戻る",
  });
});

test("unchecked: the editor says nothing is recorded", () => {
  assert.deepEqual(editorTexts(false), {
    guide: "右側（修正後）の文を、正しい文に修正してください。この文で置き換えます（記録はしません）。",
    hint: "⌘Enter: 置き換える　Esc: 戻る",
  });
});
