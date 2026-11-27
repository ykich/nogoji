// The first-run window 「nogoji の準備」: consent, progress, done, cancel and
// retry, against the fake backend.

import type { Page } from "@playwright/test";
import {
  ALL_MISSING,
  NOTHING_NEEDED,
  PROOFREAD_BYTES,
  SUDACHI_ZIP_BYTES,
  ZENZ_BYTES,
  expect,
  onboardingState,
  progress,
  running,
  test,
} from "./fixtures.ts";

const PAGE = "/onboarding.html";

function lines(page: Page, id: string) {
  return page.locator(`#${id} li`);
}

function button(page: Page, name: string) {
  return page.getByRole("button", { name, exact: true });
}

/** The download part's buttons on screen, in page order. */
function visibleButtons(page: Page) {
  return page.locator('section[aria-labelledby="download-heading"] .onboarding-buttons button:visible');
}

test("consent shows the sizes, the sources and the network note, and starts nothing", async ({
  page,
  openWithFake,
}) => {
  const backend = await openWithFake(PAGE, onboardingState());
  await expect(lines(page, "consent-sizes")).toHaveText([
    "ダウンロードする量は約 1.6 GB です。",
    "ディスクの空きが約 2.2 GB 必要です。",
  ]);
  await expect(page.locator("#sources-lead")).toHaveText("ダウンロード元は次のとおりです。");
  await expect(lines(page, "sources")).toHaveText([
    "Hugging Face: zenz-v3.2-small（作者: Miwa-Keita）",
    "Hugging Face: nogoji の修正用モデル",
    "GitHub: SudachiDict（作者: Works Applications）",
  ]);
  await expect(lines(page, "consent-notes")).toHaveText([
    "nogoji がネットワークを使うのは、このダウンロードのときだけです。",
    "「ダウンロードする」を押すまで、何もダウンロードしません。",
  ]);
  await expect(page.locator("#consent-replaces")).toBeHidden();
  await expect(visibleButtons(page)).toHaveText(["ダウンロードする", "あとで"]);
  await expect(page.locator("#accessibility")).toBeHidden();

  // The consent part polls once and stops: nothing changes there by itself.
  await page.waitForTimeout(1_500);
  expect(await backend.count("onboarding_start")).toBe(0);
  expect(await backend.count("onboarding_progress")).toBe(1);

  await button(page, "ダウンロードする").click();
  await expect(page.locator("#bar-block")).toBeVisible();
  expect(await backend.count("onboarding_start")).toBe(1);
  await expect(page.locator("#consent")).toBeHidden();
  await expect(page.locator("#accessibility")).toBeVisible();
  await expect(visibleButtons(page)).toHaveText(["中止", "閉じる"]);
});

test("the bar advances across the files, including the dictionary's extraction", async ({
  page,
  openWithFake,
}) => {
  const backend = await openWithFake(PAGE, onboardingState());
  await button(page, "ダウンロードする").click();
  const bar = page.locator("#bar");
  const text = page.locator("#bar-text");
  await expect(text).toHaveText("0%　");
  await expect(lines(page, "state-lines")).toHaveText([
    "ダウンロードしています…",
    "このウィンドウを閉じても、ダウンロードは続きます。",
  ]);

  const steps = [
    { snapshot: running("zenz", "downloading", ZENZ_BYTES / 2, ZENZ_BYTES / 2), percent: 1, file: "zenz-v3.2-small（ダウンロード中）" },
    {
      snapshot: running("proofread", "downloading", PROOFREAD_BYTES / 2, ZENZ_BYTES + PROOFREAD_BYTES / 2),
      percent: 44,
      file: "nogoji の修正用モデル（ダウンロード中）",
    },
    {
      snapshot: running("sudachi-dict", "downloading", SUDACHI_ZIP_BYTES / 2, ZENZ_BYTES + PROOFREAD_BYTES + SUDACHI_ZIP_BYTES / 2),
      percent: 86,
      file: "SudachiDict（ダウンロード中）",
    },
    {
      snapshot: running("sudachi-dict", "extracting", 101_118_001, ZENZ_BYTES + PROOFREAD_BYTES + SUDACHI_ZIP_BYTES + 101_118_001),
      percent: 94,
      file: "SudachiDict（取り出し中）",
    },
  ];
  for (const step of steps) {
    await backend.setDownload(step.snapshot);
    await expect(text).toHaveText(`${step.percent}%　いまのファイル: ${step.file}`);
    await expect(bar).toHaveJSProperty("value", step.percent);
  }
});

test("done, then the engine loads, then polling stops once the permission is granted", async ({
  page,
  openWithFake,
}) => {
  const backend = await openWithFake(PAGE, onboardingState({ accessibility: true }));
  await button(page, "ダウンロードする").click();
  await expect(page.locator("#bar-block")).toBeVisible();

  // Rust: the job is done and the watcher has started the worker.
  await backend.set({
    status: NOTHING_NEEDED,
    progress: progress({ ...running("sudachi-dict", "extracting", 1, 1), state: "done" }, { kind: "loading" }),
  });
  await expect(lines(page, "state-lines")).toHaveText(["ダウンロードが終わりました。", "モデルを読み込んでいます…"]);
  await expect(page.locator("#bar-block")).toBeHidden();
  await expect(visibleButtons(page)).toHaveText(["閉じる"]);

  await backend.set({
    progress: progress({ ...running("sudachi-dict", "extracting", 1, 1), state: "done" }, { kind: "ready" }),
  });
  await expect(lines(page, "state-lines")).toHaveText([
    "ダウンロードが終わりました。",
    "準備できました。文章を選んで ⌃⌥X を押すと、修正できます。",
  ]);
  await expect(page.locator("#accessibility-state")).toHaveText("いまの状態: 許可されています");

  // Done, settled and granted: no more rounds (at 500 ms there would be 4).
  const polls = await backend.count("onboarding_progress");
  await page.waitForTimeout(2_000);
  expect(await backend.count("onboarding_progress")).toBe(polls);
});

test("cancel, then 「もう一度」 starts again", async ({ page, openWithFake }) => {
  const backend = await openWithFake(PAGE, onboardingState());
  await button(page, "ダウンロードする").click();
  await backend.setDownload(running("proofread", "downloading", 1_000, ZENZ_BYTES + 1_000));
  await expect(page.locator("#bar-text")).toContainText("nogoji の修正用モデル");

  // What `onboarding_status` says after the cancel: zenz is in place.
  await backend.set({
    status: {
      ...ALL_MISSING,
      assets: ["proofread", "sudachi-dict"],
      download_bytes: PROOFREAD_BYTES + SUDACHI_ZIP_BYTES,
    },
  });
  await button(page, "中止").click();
  await expect(lines(page, "state-lines")).toHaveText([
    "ダウンロードを中止しました。",
    "「もう一度」を押すと、残りだけをダウンロードします。終わったファイルはそのまま使います。",
    "残りは約 1.6 GB です。",
  ]);
  expect(await backend.count("onboarding_cancel")).toBe(1);
  await expect(visibleButtons(page)).toHaveText(["もう一度", "あとで"]);
  await expect(page.locator("#error")).toBeHidden();
  await expect(page.locator("#bar-block")).toBeHidden();

  await button(page, "もう一度").click();
  await expect(page.locator("#bar-block")).toBeVisible();
  expect(await backend.count("onboarding_start")).toBe(2);
  await expect(visibleButtons(page)).toHaveText(["中止", "閉じる"]);
});

test("the files that would be replaced are named before anything starts", async ({ page, openWithFake }) => {
  await openWithFake(
    PAGE,
    onboardingState({ status: { ...ALL_MISSING, replaces: ["zenz", "sudachi-dict"] } }),
  );
  await expect(lines(page, "consent-replaces")).toHaveText([
    "大きさが予定と違うファイルがあります。",
    "すでにある zenz-v3.2-small のモデルは、置き換えます。",
    "すでにある SudachiDict の辞書は、置き換えます。",
  ]);
  await expect(page.locator("#consent-replaces")).toBeVisible();
});
