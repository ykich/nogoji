// The first-run window: the Japanese messages for the reasons Rust gives,
// and the Accessibility part.

import type { DownloadError } from "../src/onboarding-messages.ts";
import { MODELS_DIR, ZENZ_BYTES, expect, onboardingState, progress, running, test } from "./fixtures.ts";

const PAGE = "/onboarding.html";
const RETRY = "「もう一度」を押してください。";

/** A job that stopped on `error` while fetching zenz. */
function failedOn(error: DownloadError) {
  return progress({ ...running("zenz", "downloading", 10, 10), state: "failed", error });
}

const CASES: { name: string; error: DownloadError; message: string }[] = [
  {
    name: "network timeout",
    error: { kind: "network", cause: "timeout" },
    message: `ダウンロードが途中で止まりました。インターネットへの接続を確かめてから、${RETRY}`,
  },
  {
    name: "hash mismatch",
    error: { kind: "hash-mismatch" },
    message: `届いたファイルが、予定のものと違いました。そのファイルは使っていません。${RETRY}`,
  },
  {
    name: "not enough disk, with the GB numbers",
    error: { kind: "not-enough-disk", needed: 2_119_813_843, available: 1_049_999_999 },
    message: `ディスクの空きが足りません。約 2.2 GB 必要ですが、空きは約 1.0 GB です。空きを作ってから、${RETRY}`,
  },
  {
    name: "unsafe destination, with the folder",
    error: { kind: "unsafe-destination", reason: "symlink" },
    message: `保存先がシンボリックリンクになっているので、保存しませんでした。モデルのフォルダを確かめてください: ${MODELS_DIR}`,
  },
];

for (const { name, error, message } of CASES) {
  test(`a failed download says why: ${name}`, async ({ page, openWithFake }) => {
    // The window is shown again after the job stopped.
    await openWithFake(PAGE, onboardingState({ progress: failedOn(error) }));
    await expect(page.locator("#error")).toHaveText(message);
    await expect(page.locator("#error")).toBeVisible();
    await expect(page.locator("#state-lines li").first()).toHaveText(
      "「もう一度」を押すと、残りだけをダウンロードします。終わったファイルはそのまま使います。",
    );
    await expect(page.getByRole("button", { name: "もう一度", exact: true })).toBeVisible();
  });
}

test("a refused start is shown until the next press", async ({ page, openWithFake }) => {
  const backend = await openWithFake(
    PAGE,
    onboardingState({ refusals: { onboarding_start: { kind: "already-running" } } }),
  );
  await page.getByRole("button", { name: "ダウンロードする", exact: true }).click();
  await expect(page.locator("#error")).toHaveText("ダウンロードはもう始まっています。");
  expect(await backend.count("onboarding_start")).toBe(1);
});

test("the Accessibility state flips from まだ to 許可されています", async ({ page, openWithFake }) => {
  const backend = await openWithFake(
    PAGE,
    onboardingState({ progress: progress(running("zenz", "downloading", 10, 10)) }),
  );
  const state = page.locator("#accessibility-state");
  await expect(page.locator("#accessibility")).toBeVisible();
  await expect(state).toHaveText("いまの状態: まだ許可されていません");

  await page.getByRole("button", { name: "システム設定を開く", exact: true }).click();
  await expect.poll(() => backend.count("onboarding_open_accessibility")).toBe(1);
  await expect(page.locator("#accessibility-error")).toBeHidden();

  // The user turns nogoji on in System Settings; the page reads it once a second.
  await backend.set({ accessibility: true });
  await expect(state).toHaveText("いまの状態: 許可されています");
  // The download goes on meanwhile.
  await backend.setDownload(running("zenz", "downloading", ZENZ_BYTES, ZENZ_BYTES));
  await expect(page.locator("#bar-text")).toContainText("3%");
});

test("an Accessibility state that cannot be read says so", async ({ page, openWithFake }) => {
  await openWithFake(
    PAGE,
    onboardingState({
      progress: progress(running("zenz", "downloading", 10, 10)),
      refusals: { onboarding_accessibility: "AXIsProcessTrusted failed" },
    }),
  );
  await expect(page.locator("#accessibility-state")).toHaveText("いまの状態: 確かめられませんでした");
});
