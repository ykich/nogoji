// The keys and key names that differ by OS. The pages tell the OS from the
// user agent (src/os.ts), so WebKit given WebView2's user agent runs the
// Windows path; without it, the macOS path, which must stay as it was.

import type { Page } from "@playwright/test";
import type { FakeBackend, FakeState } from "./fake-tauri.ts";
import { expect, onboardingState, test } from "./fixtures.ts";

/** WebView2 on Windows 11. */
const WEBVIEW2 =
  "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36 Edg/131.0.0.0";

const OUTPUT = "明日は休みです。";

/** Q135: the copy of the selection stays in Win+V (Windows only). */
const CLIPBOARD_HISTORY =
  "nogoji は選んだ文章を Ctrl+C でコピーします。そのため文章は、クリップボードの履歴（Win+V）がオンなら、そこに残ります。クラウドのクリップボードがオンなら、ほかのデバイスにも送られます。";

const PROOFREAD_REPLIES = {
  proofread_view: { kind: "unchanged", notes: [], output: OUTPUT },
  proofread_record_edits: { enabled: false, checked: false },
  proofread_record: null,
};

const SETTINGS_REPLIES = {
  settings_get: {
    hotkey: { hotkey: "Ctrl+Alt+X", label: "Ctrl+Alt+X" },
    strength: "strong",
    select_all_when_empty: true,
    kana_style: true,
  },
  settings_login_item: { available: false, enabled: false, note: "開発版では使えません。" },
  settings_user_words: { entries: [], skipped: 0, max_entries: 2000, blocked: null },
  "plugin:app|version": "0.3.0",
};

type Open = (path: string, state: FakeState) => Promise<FakeBackend>;

/** The proofread window with a result shown and its checkbox state loaded. */
async function openProofread(page: Page, openWithFake: Open): Promise<FakeBackend> {
  const backend = await openWithFake("/index.html", onboardingState({ replies: PROOFREAD_REPLIES }));
  await expect(page.locator("#record-button")).toBeVisible();
  await expect(page.locator("#record-edits-label")).toHaveAttribute("data-loaded", "true");
  return backend;
}

test.describe("macOS", () => {
  test("the record button and the 全文 option name ⌘", async ({ page, openWithFake }) => {
    await openProofread(page, openWithFake);
    await expect(page.locator("#record-button")).toHaveText("手で修正する…（⌘E）");

    await openWithFake("/settings.html", onboardingState({ replies: SETTINGS_REPLIES }));
    await expect(page.locator("#select-all-key")).toHaveText("⌘A");
    await expect(page.locator("#login-item-label")).toHaveText("ログイン時に起動する");
    await expect(page.locator("#login-item-what")).toHaveText("Mac にログインすると、nogoji がメニューバーに出ます。");
    // Loaded (the label comes from settings_get), and still no GPU note.
    await expect(page.locator("#hotkey-current")).toHaveText("Ctrl+Alt+X");
    await expect(page.locator("#gpu-note")).toBeHidden();
    await expect(page.locator("#clipboard-history-note")).toBeHidden();

    const backend = await openWithFake("/onboarding.html", onboardingState());
    await expect(page.locator("#later-note")).toHaveText(
      "あとでダウンロードするときは、メニューバーのアイコンから「モデルをダウンロード…」を選びます。",
    );
    await expect(page.locator("#clipboard-history")).toBeHidden();
    // The accessibility part is still there on macOS once a download starts.
    await page.getByRole("button", { name: "ダウンロードする", exact: true }).click();
    await expect(page.locator("#accessibility")).toBeVisible();
    await expect.poll(() => backend.count("onboarding_accessibility")).toBeGreaterThan(0);
  });
});

test.describe("Windows", () => {
  test.use({ userAgent: WEBVIEW2 });

  test("Ctrl+E opens the editor and Ctrl+Enter replaces; the Win key does nothing", async ({ page, openWithFake }) => {
    const backend = await openProofread(page, openWithFake);
    await expect(page.locator("#record-button")).toHaveText("手で修正する…（Ctrl+E）");

    await page.keyboard.press("Meta+KeyE");
    await expect(page.locator("#editor-text")).toBeHidden();
    await page.keyboard.press("Control+KeyE");
    await expect(page.locator("#editor-text")).toBeFocused();
    await expect(page.locator("#hint")).toHaveText("Ctrl+Enter: 置き換える　Esc: 戻る");

    await page.keyboard.press("Meta+Enter");
    // Let a wrongly sent command reach the fake before counting.
    await page.waitForTimeout(300);
    expect(await backend.count("proofread_record")).toBe(0);
    await page.keyboard.press("Control+Enter");
    await expect.poll(() => backend.count("proofread_record")).toBe(1);
  });

  test("the settings window names Ctrl, Alt and Win, and tells about Win+V", async ({ page, openWithFake }) => {
    await openWithFake("/settings.html", onboardingState({ replies: SETTINGS_REPLIES }));
    await expect(page.locator("#hotkey-current")).toHaveText("Ctrl+Alt+X");
    await expect(page.locator("#select-all-key")).toHaveText("Ctrl+A");
    await expect(page.locator("#login-item-label")).toHaveText("サインイン時に起動する");
    await expect(page.getByLabel("サインイン時に起動する")).toBeDisabled();
    await expect(page.locator("#login-item-what")).toHaveText(
      "Windows にサインインすると、nogoji がタスクバーの右下（通知領域）に出ます。",
    );
    await expect(page.locator("#clipboard-history-note")).toHaveText(CLIPBOARD_HISTORY);

    await page.locator("#hotkey-record").click();
    await expect(page.locator("#hotkey-guide")).toContainText("Ctrl / Alt / Win のどれかと");
    await page.keyboard.down("Control");
    await page.keyboard.down("Alt");
    await expect(page.locator("#hotkey-current")).toHaveText("Ctrl+Alt+…");
    await page.keyboard.up("Alt");
    await page.keyboard.up("Control");
    await expect(page.locator("#hotkey-error")).toHaveText(
      "キーを受け取れませんでした。Windows かほかのアプリが、この組み合わせを先に使っている可能性があります。別の組み合わせを選んでください。",
    );
  });

  test("the first-run window tells about Win+V and never asks for the accessibility permission", async ({
    page,
    openWithFake,
  }) => {
    const backend = await openWithFake("/onboarding.html", onboardingState());
    await expect(page.locator("#later-note")).toHaveText(
      "あとでダウンロードするときは、タスクバーの右下（通知領域）の nogoji のアイコンから「モデルをダウンロード…」を選びます。",
    );
    // Before the download too: the copy happens whenever the shortcut runs.
    await expect(page.locator("#clipboard-history")).toBeVisible();
    await expect(page.locator("#clipboard-history-lines")).toHaveText(CLIPBOARD_HISTORY);
    await expect(page.locator("#clipboard-history-lines li")).toHaveCount(3);
    await page.getByRole("button", { name: "ダウンロードする", exact: true }).click();
    await expect(page.locator("#bar-block")).toBeVisible();
    await page.waitForTimeout(1_500);
    await expect(page.locator("#accessibility")).toBeHidden();
    expect(await backend.count("onboarding_accessibility")).toBe(0);
    expect(await backend.count("onboarding_open_accessibility")).toBe(0);
  });
});

test("the no-GPU note shows only when Rust says the models run on the CPU", async ({ page, openWithFake }) => {
  await openWithFake("/settings.html", onboardingState({ replies: SETTINGS_REPLIES }));
  await expect(page.locator("#hotkey-current")).toHaveText("Ctrl+Alt+X");
  await expect(page.locator("#gpu-note")).toBeHidden();

  const cpuOnly = { ...SETTINGS_REPLIES, settings_get: { ...SETTINGS_REPLIES.settings_get, cpu_only: true } };
  await openWithFake("/settings.html", onboardingState({ replies: cpuOnly }));
  await expect(page.locator("#gpu-note")).toHaveText("GPU が見つからないため、文章の修正に数秒かかります。");
});

test("with the GPU turned off in config.toml, the note says so instead", async ({ page, openWithFake }) => {
  const gpuOff = {
    ...SETTINGS_REPLIES,
    settings_get: { ...SETTINGS_REPLIES.settings_get, cpu_only: true, gpu_off_in_config: true },
  };
  await openWithFake("/settings.html", onboardingState({ replies: gpuOff }));
  await expect(page.locator("#gpu-note")).toBeVisible();
  await expect(page.locator("#gpu-note")).toHaveText(
    "設定ファイルで GPU を使わないようにしているため、文章の修正に数秒かかります。",
  );
});
