// Smoke tests of the settings and licenses windows: each page loads with
// the fake backend and draws its main parts.

import { expect, onboardingState, test } from "./fixtures.ts";

const SETTINGS_REPLIES = {
  settings_get: {
    hotkey: { hotkey: "Ctrl+Option+X", label: "⌃⌥X" },
    strength: "strong",
    select_all_when_empty: true,
    kana_style: true,
  },
  settings_login_item: { available: false, enabled: false, note: "開発版では使えません。" },
  settings_user_words: { entries: ["Hono", "Zenn"], skipped: 0, max_entries: 2000, blocked: null },
  "plugin:app|version": "0.1.1",
};

const LICENSES_TEXT = "nogoji\n\nMIT License\n\nCopyright (c) 2026 ykich\n";

test("the settings page draws its sections", async ({ page, openWithFake }) => {
  const backend = await openWithFake("/settings.html", onboardingState({ replies: SETTINGS_REPLIES }));
  await expect(page.locator("#hotkey-current")).toHaveText("⌃⌥X");
  await expect(page.locator("#hotkey-guide")).toHaveText("「変更」を押してから、新しい組み合わせを押します。");
  await expect(page.locator('input[name="strength"][value="strong"]')).toBeChecked();
  await expect(page.locator("#select-all")).toBeChecked();
  await expect(page.getByLabel("ひらがなで書くのがふつうの語を、ひらがなにする")).toBeChecked();
  await expect(page.locator("#login-item")).toBeDisabled();
  await expect(page.locator("#login-item-note")).toHaveText("開発版では使えません。");
  await expect(page.locator("#user-words-list .word-text")).toHaveText(["Hono", "Zenn"]);
  await expect(page.locator("#user-words-count")).toHaveText("登録 2 語（上限 2000 語）");
  await expect(page.locator("#about-name")).toHaveText("nogoji 0.1.1");
  await expect(page.locator("main .error:visible")).toHaveCount(0);

  // Rust emits settings:opened each time the window is shown again.
  expect(await backend.count("settings_get")).toBe(1);
  await backend.emit("settings:opened");
  await expect.poll(() => backend.count("settings_get")).toBe(2);
});

const KANA_STYLE_LABEL = "ひらがなで書くのがふつうの語を、ひらがなにする";

test("unchecking the kana-style option saves it through Rust", async ({ page, openWithFake }) => {
  const backend = await openWithFake(
    "/settings.html",
    onboardingState({ replies: { ...SETTINGS_REPLIES, settings_set_kana_style: false } }),
  );
  const checkbox = page.getByLabel(KANA_STYLE_LABEL);
  await expect(checkbox).toBeChecked();
  await checkbox.uncheck();
  await expect.poll(() => backend.count("settings_set_kana_style")).toBe(1);
  expect((await backend.calls("settings_set_kana_style"))[0]?.args).toEqual({ enabled: false });
  await expect(checkbox).not.toBeChecked();
  await expect(page.locator("#kana-style-error")).toBeHidden();
});

test("a failed save of the kana-style option shows the saved value again", async ({ page, openWithFake }) => {
  const message = "設定を保存できませんでした。元の設定のままです。";
  await openWithFake(
    "/settings.html",
    onboardingState({ replies: SETTINGS_REPLIES, refusals: { settings_set_kana_style: message } }),
  );
  const checkbox = page.getByLabel(KANA_STYLE_LABEL);
  await checkbox.click();
  await expect(page.locator("#kana-style-error")).toHaveText(message);
  await expect(checkbox).toBeChecked();
});

test("the licenses page shows the text and closes on Esc", async ({ page, openWithFake }) => {
  const backend = await openWithFake(
    "/licenses.html",
    onboardingState({ replies: { licenses_text: LICENSES_TEXT, licenses_close: null } }),
  );
  const text = page.locator("#licenses-text");
  await expect(text).toBeVisible();
  await expect(text).toContainText("Copyright (c) 2026 ykich");
  await expect(text).toBeFocused();
  await expect(page.locator("#licenses-error")).toBeHidden();

  await page.keyboard.press("Escape");
  await expect.poll(() => backend.count("licenses_close")).toBe(1);
});
