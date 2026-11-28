// The proofread window's 「手で修正する」 editor, with `feedback_enabled`
// off (the default) and on. The fake answers `proofread_record_edits` as
// Rust would for each config.toml (commands::RecordSetting).

import type { Page } from "@playwright/test";
import type { FakeBackend } from "./fake-tauri.ts";
import { expect, onboardingState, test } from "./fixtures.ts";

const OUTPUT = "明日は休みです。";
const FIXED = "明日はお休みです。";

function replies(recordSetting: { enabled: boolean; checked: boolean }): Record<string, unknown> {
  return {
    proofread_view: { kind: "unchanged", notes: [], output: OUTPUT },
    proofread_record_edits: recordSetting,
    proofread_record: null,
    proofread_set_record_edits: true,
  };
}

async function openEditor(page: Page, backend: FakeBackend): Promise<void> {
  await expect(page.locator("#record-button")).toBeVisible();
  await expect.poll(() => backend.count("proofread_record_edits")).toBe(1);
  // The page has handled the answer (hidden before and after looks the same).
  await expect(page.locator("#record-edits-label")).toHaveAttribute("data-loaded", "true");
  await page.keyboard.press("Meta+KeyE");
  await expect(page.locator("#editor-text")).toBeFocused();
  await expect(page.locator("#editor-text")).toHaveValue(OUTPUT);
}

async function replaceWith(page: Page, backend: FakeBackend, text: string): Promise<unknown> {
  await page.locator("#editor-text").fill(text);
  await page.keyboard.press("Meta+Enter");
  await expect.poll(() => backend.count("proofread_record")).toBe(1);
  return (await backend.calls("proofread_record"))[0]?.args;
}

test("feedback off: no checkbox, no word about recording, and ⌘Enter does not ask to record", async ({
  page,
  openWithFake,
}) => {
  // A config.toml from 0.1.0 may still say record_edits = true; Rust then
  // answers checked: false (and refuses to write anyway).
  const backend = await openWithFake("/index.html", onboardingState({ replies: replies({ enabled: false, checked: false }) }));
  await openEditor(page, backend);

  await expect(page.locator("#record-edits-label")).toBeHidden();
  await expect(page.locator("#editor-guide")).toHaveText("右側（修正後）の文を、正しい文に修正してください。この文で置き換えます。");
  await expect(page.locator("#hint")).toHaveText("⌘Enter: 置き換える　Esc: 戻る");
  // innerText: only what is shown (the hidden label stays in the DOM).
  expect(await page.locator("body").innerText()).not.toContain("記録");

  expect(await replaceWith(page, backend, FIXED)).toEqual({ gold: FIXED, record: false });
  expect(await backend.count("proofread_set_record_edits")).toBe(0);
});

test("feedback on: the checkbox shows the saved state and ⌘Enter sends it", async ({ page, openWithFake }) => {
  const backend = await openWithFake("/index.html", onboardingState({ replies: replies({ enabled: true, checked: true }) }));
  await openEditor(page, backend);

  const checkbox = page.locator("#record-edits");
  await expect(page.locator("#record-edits-label")).toBeVisible();
  await expect(checkbox).toBeChecked();
  await expect(checkbox).toBeEnabled();
  await expect(page.locator("#editor-guide")).toHaveText(
    "右側（修正後）の文を、正しい文に修正してください。記録してから、この文で置き換えます。",
  );
  await expect(page.locator("#hint")).toHaveText("⌘Enter: 記録して置き換える　Esc: 戻る");

  expect(await replaceWith(page, backend, FIXED)).toEqual({ gold: FIXED, record: true });
});

test("feedback on: unchecking saves the choice and changes the texts", async ({ page, openWithFake }) => {
  const backend = await openWithFake("/index.html", onboardingState({ replies: replies({ enabled: true, checked: true }) }));
  await openEditor(page, backend);

  await page.locator("#record-edits").uncheck();
  await expect.poll(() => backend.count("proofread_set_record_edits")).toBe(1);
  expect((await backend.calls("proofread_set_record_edits"))[0]?.args).toEqual({ enabled: false });
  await expect(page.locator("#editor-guide")).toHaveText(
    "右側（修正後）の文を、正しい文に修正してください。この文で置き換えます（記録はしません）。",
  );
  await expect(page.locator("#hint")).toHaveText("⌘Enter: 置き換える　Esc: 戻る");

  expect(await replaceWith(page, backend, FIXED)).toEqual({ gold: FIXED, record: false });
});

test("a failed load: no checkbox, the reason without naming recording, and ⌘Enter does not ask to record", async ({
  page,
  openWithFake,
}) => {
  const backend = await openWithFake(
    "/index.html",
    onboardingState({
      replies: replies({ enabled: true, checked: true }),
      refusals: { proofread_record_edits: "読めない" },
    }),
  );
  await openEditor(page, backend);

  await expect(page.locator("#editor-error")).toHaveText(
    "編集欄の設定を読み込めませんでした。この文で置き換えることはできます。\n読めない",
  );
  await expect(page.locator("#record-edits-label")).toBeHidden();
  expect(await page.locator("body").innerText()).not.toContain("記録");

  expect(await replaceWith(page, backend, FIXED)).toEqual({ gold: FIXED, record: false });
  expect(await backend.count("proofread_set_record_edits")).toBe(0);
});
