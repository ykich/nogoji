// The fake backend for the page tests. Two init scripts run before any page
// script:
//
// 1. The official `mockIPC` of @tauri-apps/api (mocks.cjs, loaded as it is
//    shipped, inside a CommonJS-style wrapper). It installs
//    `window.__TAURI_INTERNALS__.invoke` and the event plugin, the same
//    entry points the real WKWebView injects.
// 2. `installFake`, which hands `mockIPC` a scripted backend. The backend
//    lives in the page so that a refusal reaches the page exactly as Rust
//    sends it: a plain `{ kind: … }` object, not an Error.
//
// The test changes the backend's state and reads its call log through
// `FakeBackend` (page.evaluate).

import { readFileSync } from "node:fs";
import type { Page } from "@playwright/test";
import type { Progress, Snapshot, Status } from "../src/onboarding-choice.ts";

/** mocks.cjs of the installed @tauri-apps/api (pinned in package.json). */
const MOCKS_PATH = `${import.meta.dirname}/../node_modules/@tauri-apps/api/mocks.cjs`;

/** Where the page finds the module's exports. */
const MOCKS_GLOBAL = "__nogojiTauriMocks";

/** What the fake answers. Everything is plain data (it is sent to the page). */
export interface FakeState {
  status: Status;
  progress: Progress;
  /** The Accessibility permission. */
  accessibility: boolean;
  /** The snapshot `onboarding_start` switches to (and returns). */
  startSnapshot: Snapshot;
  /** Fixed answers of other commands (settings, licenses, the app plugin). */
  replies: Record<string, unknown>;
  /** A command listed here throws this value (as Rust's `Err`) until removed. */
  refusals: Record<string, unknown>;
}

export interface Call {
  cmd: string;
  /** `Date.now()` in the page (the fake clock's time when it is installed). */
  at: number;
  /** The arguments the page passed (plain data). */
  args: unknown;
}

/** The page-side handle; also read by `FakeBackend`. */
interface PageFake {
  state: FakeState;
  calls: Call[];
  /** Commands the fake does not know (a test fails on any). */
  unknown: string[];
}

declare global {
  interface Window {
    __nogojiFake: PageFake;
  }
}

function mocksScript(): string {
  const source = readFileSync(MOCKS_PATH, "utf8");
  return `(function () {\nvar exports = {};\n${source}\nwindow.${MOCKS_GLOBAL} = exports;\n})();`;
}

/**
 * Runs in the page, before its scripts. Self-contained: Playwright sends
 * the function's source, so it may not use anything from this module.
 */
function installFake(input: { initial: FakeState; mocksGlobal: string }): void {
  type MockIpc = (
    handler: (cmd: string, args: unknown) => unknown,
    options: { shouldMockEvents: boolean },
  ) => void;
  const globals = window as unknown as Record<string, { mockIPC: MockIpc } | undefined>;
  const mocks = globals[input.mocksGlobal];
  if (mocks === undefined) {
    throw new Error("mockIPC was not loaded");
  }
  const fake: PageFake = { state: input.initial, calls: [], unknown: [] };
  window.__nogojiFake = fake;

  function onboarding(cmd: string): { handled: boolean; value?: unknown } {
    const state = fake.state;
    switch (cmd) {
      case "onboarding_status":
        return { handled: true, value: state.status };
      case "onboarding_progress":
        return { handled: true, value: state.progress };
      case "onboarding_start":
        if (state.progress.download.state === "running") {
          throw { kind: "already-running" };
        }
        state.progress = { ...state.progress, download: { ...state.startSnapshot } };
        return { handled: true, value: state.progress.download };
      case "onboarding_cancel":
        if (state.progress.download.state !== "running") {
          throw { kind: "not-running" };
        }
        state.progress = {
          ...state.progress,
          download: { ...state.progress.download, state: "cancelled", error: null },
        };
        return { handled: true, value: null };
      case "onboarding_accessibility":
        return { handled: true, value: state.accessibility };
      case "onboarding_open_accessibility":
      case "onboarding_close":
        return { handled: true, value: null };
      default:
        return { handled: false };
    }
  }

  function handle(cmd: string, args: unknown): unknown {
    fake.calls.push({ cmd, at: Date.now(), args });
    if (Object.hasOwn(fake.state.refusals, cmd)) {
      throw fake.state.refusals[cmd];
    }
    const answer = onboarding(cmd);
    if (answer.handled) {
      return answer.value;
    }
    if (Object.hasOwn(fake.state.replies, cmd)) {
      return fake.state.replies[cmd];
    }
    fake.unknown.push(cmd);
    throw `the fake backend does not know ${cmd}`;
  }

  // Events (`listen`) are handled inside mockIPC; `emit` reaches listeners.
  mocks.mockIPC((cmd, args) => handle(cmd, args), { shouldMockEvents: true });
}

/** The test's side of the fake. */
export class FakeBackend {
  constructor(private readonly page: Page) {}

  /** Replaces the given parts of the state (the next calls see them). */
  async set(patch: Partial<FakeState>): Promise<void> {
    await this.page.evaluate((next) => {
      Object.assign(window.__nogojiFake.state, next);
    }, patch);
  }

  /** Shorthand: the download snapshot, keeping the engine as it is. */
  async setDownload(download: Snapshot): Promise<void> {
    await this.page.evaluate((next) => {
      const state = window.__nogojiFake.state;
      state.progress = { ...state.progress, download: next };
    }, download);
  }

  async setProgress(progress: Progress): Promise<void> {
    await this.set({ progress });
  }

  async calls(cmd?: string): Promise<Call[]> {
    const calls = await this.page.evaluate(() => window.__nogojiFake.calls);
    return cmd === undefined ? calls : calls.filter((call) => call.cmd === cmd);
  }

  async count(cmd: string): Promise<number> {
    return (await this.calls(cmd)).length;
  }

  async unknown(): Promise<string[]> {
    return this.page.evaluate(() => window.__nogojiFake.unknown);
  }

  /** Sends a Tauri event to the page's listeners, as Rust's `emit` would. */
  async emit(event: string, payload: unknown = null): Promise<void> {
    await this.page.evaluate(
      async (message) => {
        await window.__TAURI_INTERNALS__.invoke("plugin:event|emit", message);
      },
      { event, payload },
    );
  }
}

declare global {
  interface Window {
    __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown) => Promise<unknown> };
  }
}

/** Adds both init scripts; call before `page.goto`. */
export async function installFakeBackend(page: Page, initial: FakeState): Promise<FakeBackend> {
  await page.addInitScript({ content: mocksScript() });
  await page.addInitScript(installFake, { initial, mocksGlobal: MOCKS_GLOBAL });
  return new FakeBackend(page);
}
