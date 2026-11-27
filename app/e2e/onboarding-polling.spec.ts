// The first-run window's polling: every 500 ms while it has the keyboard,
// every 2 s behind another app, none while hidden. Time is Playwright's
// fake clock, paused so that only the test moves it: the gaps are exact
// and the test does not wait for them.
//
// Focus and visibility are simulated: the test dispatches the window's
// `blur` / `focus` and the document's `visibilitychange` (with
// `document.hidden` overridden), the events WKWebView sends when another
// app comes to the front or Rust hides the window.

import type { Page } from "@playwright/test";
import type { FakeBackend } from "./fake-tauri.ts";
import { expect, onboardingState, progress, running, test } from "./fixtures.ts";

const PAGE = "/onboarding.html";
const START = Date.UTC(2026, 0, 1);

/** The gaps between the progress polls made strictly after `since`. */
async function gapsSince(backend: FakeBackend, since: number): Promise<number[]> {
  const times = (await backend.calls("onboarding_progress")).map((call) => call.at).filter((at) => at > since);
  return times.slice(1).map((at, index) => at - (times[index] ?? at));
}

async function now(page: Page): Promise<number> {
  return page.evaluate(() => Date.now());
}

/**
 * Fake time that moves only with `runFor`: without the pause it would also
 * flow in real time, and a gap could read 501 ms.
 */
async function freezeClock(page: Page): Promise<void> {
  await page.clock.install({ time: START });
  await page.clock.pauseAt(START + 1_000);
}

async function setHidden(page: Page, hidden: boolean): Promise<void> {
  await page.evaluate((value) => {
    Object.defineProperty(document, "hidden", { configurable: true, get: () => value });
    document.dispatchEvent(new Event("visibilitychange"));
  }, hidden);
}

test("polls every 500 ms in front, every 2 s behind another app, and not while hidden", async ({
  page,
  openWithFake,
}) => {
  await freezeClock(page);
  const backend = await openWithFake(
    PAGE,
    onboardingState({ progress: progress(running("zenz", "downloading", 10, 10)) }),
  );
  await expect(page.locator("#bar-block")).toBeVisible();
  expect(await page.evaluate(() => document.hasFocus())).toBe(true);

  let since = await now(page);
  await page.clock.runFor(3_000);
  const front = await gapsSince(backend, since);
  expect(front.length).toBeGreaterThanOrEqual(4);
  expect(new Set(front)).toEqual(new Set([500]));

  // Another app comes to the front. The round already waiting keeps its
  // 500 ms; every one after it waits 2 s.
  await page.evaluate(() => window.dispatchEvent(new Event("blur")));
  await page.clock.runFor(600);
  since = await now(page);
  await page.clock.runFor(8_500);
  const behind = await gapsSince(backend, since);
  expect(behind.length).toBeGreaterThanOrEqual(3);
  expect(new Set(behind)).toEqual(new Set([2_000]));

  // Hidden (「閉じる」, Esc, the close button): no polling at all.
  await setHidden(page, true);
  const polls = await backend.count("onboarding_progress");
  await page.clock.runFor(20_000);
  expect(await backend.count("onboarding_progress")).toBe(polls);

  // Shown again (menu, hotkey): polling comes back at once, with the sizes.
  const statusCalls = await backend.count("onboarding_status");
  await setHidden(page, false);
  await expect.poll(() => backend.count("onboarding_progress")).toBe(polls + 1);
  expect(await backend.count("onboarding_status")).toBe(statusCalls + 1);
  since = await now(page);
  await page.clock.runFor(2_000);
  expect(new Set(await gapsSince(backend, since))).toEqual(new Set([500]));
});

test("polling backs off after failed rounds and recovers", async ({ page, openWithFake }) => {
  await freezeClock(page);
  const backend = await openWithFake(
    PAGE,
    onboardingState({ progress: progress(running("zenz", "downloading", 10, 10)) }),
  );
  await expect(page.locator("#bar-block")).toBeVisible();

  await backend.set({ refusals: { onboarding_progress: "the app is busy" } });
  const since = await now(page);
  await page.clock.runFor(16_000);
  const gaps = await gapsSince(backend, since);
  // 1 s, 2 s, 4 s, then at most 8 s (`MAX_BACKOFF_MS`).
  expect(gaps.slice(0, 3)).toEqual([1_000, 2_000, 4_000]);
  await expect(page.locator("#error")).toHaveText("the app is busy");

  await backend.set({ refusals: {} });
  await page.clock.runFor(8_000);
  await expect(page.locator("#error")).toBeHidden();
});
