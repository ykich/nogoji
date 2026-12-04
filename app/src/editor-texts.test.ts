// Run with `pnpm test`.
import assert from "node:assert/strict";
import { test } from "node:test";

import { editorTexts, recordButtonLabel } from "./editor-texts.ts";

test("checked: the editor says the correction is recorded first", () => {
  assert.deepEqual(editorTexts({ shown: true, checked: true }, "mac"), {
    guide: "右側（修正後）の文を、正しい文に修正してください。記録してから、この文で置き換えます。",
    hint: "⌘Enter: 記録して置き換える　Esc: 戻る",
  });
});

test("unchecked: the editor says nothing is recorded", () => {
  assert.deepEqual(editorTexts({ shown: true, checked: false }, "mac"), {
    guide: "右側（修正後）の文を、正しい文に修正してください。この文で置き換えます（記録はしません）。",
    hint: "⌘Enter: 置き換える　Esc: 戻る",
  });
});

test("without the checkbox (feedback_enabled off): the texts never mention recording", () => {
  for (const checked of [true, false]) {
    const texts = editorTexts({ shown: false, checked }, "mac");
    assert.deepEqual(texts, {
      guide: "右側（修正後）の文を、正しい文に修正してください。この文で置き換えます。",
      hint: "⌘Enter: 置き換える　Esc: 戻る",
    });
    assert.equal((texts.guide + texts.hint).includes("記録"), false);
  }
});

test("on Windows the hints name Ctrl+Enter; the guides are the same", () => {
  for (const shown of [true, false]) {
    for (const checked of [true, false]) {
      const mac = editorTexts({ shown, checked }, "mac");
      const windows = editorTexts({ shown, checked }, "windows");
      assert.equal(windows.guide, mac.guide);
      assert.equal(windows.hint, mac.hint.replace("⌘Enter", "Ctrl+Enter"));
      assert.equal(windows.hint.includes("⌘"), false);
    }
  }
  assert.equal(editorTexts({ shown: true, checked: true }, "windows").hint, "Ctrl+Enter: 記録して置き換える　Esc: 戻る");
});

test("the 「手で修正する…」 button names each OS's shortcut", () => {
  assert.equal(recordButtonLabel("mac"), "手で修正する…（⌘E）");
  assert.equal(recordButtonLabel("windows"), "手で修正する…（Ctrl+E）");
});
