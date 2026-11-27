// Shared data and the `test` fixture of the page tests. The sizes are the
// real ones from src-tauri/src/download/assets.rs, so the numbers on the
// page are the numbers a user sees.

import { expect, test as base } from "@playwright/test";
import type { AssetId, EngineStatus, Progress, Snapshot, Stage, Status } from "../src/onboarding-choice.ts";
import { FakeBackend, installFakeBackend, type FakeState } from "./fake-tauri.ts";

export const ZENZ_BYTES = 73_871_936;
export const PROOFREAD_BYTES = 1_498_332_544;
export const SUDACHI_ZIP_BYTES = 76_937_904;
export const SUDACHI_DIC_BYTES = 202_236_003;
/** `plan::DISK_MARGIN_BYTES`. */
const DISK_MARGIN_BYTES = 256 * 1024 * 1024;

export const DOWNLOAD_BYTES = ZENZ_BYTES + PROOFREAD_BYTES + SUDACHI_ZIP_BYTES;
/** `Plan::work_bytes`: the downloads plus the extracted dictionary. */
export const WORK_BYTES = DOWNLOAD_BYTES + SUDACHI_DIC_BYTES;
export const MODELS_DIR = "/tmp/nogoji-e2e/data/models";

export const ALL_MISSING: Status = {
  needed: true,
  assets: ["zenz", "proofread", "sudachi-dict"],
  download_bytes: DOWNLOAD_BYTES,
  peak_disk_bytes: WORK_BYTES + DISK_MARGIN_BYTES,
  replaces: [],
  models_dir: MODELS_DIR,
  hotkey: "⌃⌥X",
};

/** What `onboarding_status` says once the worker has started. */
export const NOTHING_NEEDED: Status = {
  ...ALL_MISSING,
  needed: false,
  assets: [],
  download_bytes: 0,
  peak_disk_bytes: 0,
};

const IDLE: Snapshot = {
  state: "not-started",
  asset: null,
  stage: null,
  asset_done: 0,
  asset_total: 0,
  overall_done: 0,
  overall_total: 0,
  error: null,
};

/** What `job::start` publishes before the first file. */
export const STARTED: Snapshot = { ...IDLE, state: "running", overall_total: WORK_BYTES };

/** A running snapshot partway through one file's stage. */
export function running(asset: AssetId, stage: Stage, assetDone: number, overallDone: number): Snapshot {
  const assetTotal = stage === "extracting" ? SUDACHI_DIC_BYTES : sizeOf(asset);
  return {
    ...STARTED,
    asset,
    stage,
    asset_done: assetDone,
    asset_total: assetTotal,
    overall_done: overallDone,
  };
}

function sizeOf(asset: AssetId): number {
  switch (asset) {
    case "zenz":
      return ZENZ_BYTES;
    case "proofread":
      return PROOFREAD_BYTES;
    default:
      return SUDACHI_ZIP_BYTES;
  }
}

export const MISSING_ENGINE: EngineStatus = { kind: "missing" };

export function progress(download: Snapshot, engine: EngineStatus = MISSING_ENGINE): Progress {
  return { download, engine };
}

export function onboardingState(patch: Partial<FakeState> = {}): FakeState {
  return {
    status: ALL_MISSING,
    progress: progress(IDLE),
    accessibility: false,
    startSnapshot: STARTED,
    replies: {},
    refusals: {},
    ...patch,
  };
}

interface Fixtures {
  /** Opens a page of the app with the fake backend. */
  openWithFake: (path: string, state: FakeState) => Promise<FakeBackend>;
}

/**
 * Every test fails on an uncaught page error, a console error, or a command
 * the fake does not know.
 */
export const test = base.extend<Fixtures>({
  openWithFake: async ({ page }, use) => {
    const problems: string[] = [];
    page.on("pageerror", (error) => problems.push(`pageerror: ${error.message}`));
    page.on("console", (message) => {
      if (message.type() === "error") {
        problems.push(`console.error: ${message.text()}`);
      }
    });
    let backend: FakeBackend | null = null;
    await use(async (path, state) => {
      backend = await installFakeBackend(page, state);
      await page.goto(path);
      return backend;
    });
    const opened = backend as FakeBackend | null;
    if (opened !== null) {
      expect(await opened.unknown(), "commands the fake does not know").toEqual([]);
    }
    expect(problems, "errors in the page").toEqual([]);
  },
});

export { expect };
