// The page tests (`pnpm e2e`): the windows' html pages in headless WebKit
// (the engine closest to the app's WKWebView), served by the vite dev
// server, with the Tauri IPC faked (e2e/fake-tauri.ts). See E2E.md.

import { defineConfig, devices } from "@playwright/test";

/**
 * Not the app's dev port (1420, `pnpm tauri dev`), so a running dev
 * session does not get in the way.
 */
const PORT = 14291;
const BASE_URL = `http://127.0.0.1:${PORT}`;

export default defineConfig({
  testDir: "e2e",
  // Under node_modules/ (git-ignored), so no run leaves files in the tree.
  outputDir: "node_modules/.cache/nogoji-e2e",
  fullyParallel: true,
  forbidOnly: true,
  retries: 0,
  reporter: "list",
  timeout: 30_000,
  expect: { timeout: 5_000 },
  use: {
    baseURL: BASE_URL,
    headless: true,
    trace: "off",
    screenshot: "off",
    video: "off",
  },
  projects: [{ name: "webkit", use: { ...devices["Desktop Safari"] } }],
  webServer: {
    command: `pnpm exec vite --host 127.0.0.1 --port ${PORT} --strictPort`,
    url: `${BASE_URL}/onboarding.html`,
    reuseExistingServer: false,
    timeout: 60_000,
    stdout: "ignore",
    stderr: "pipe",
  },
});
