import { defineConfig } from "vite";

/** Must match `build.devUrl` in src-tauri/tauri.conf.json. */
const DEV_SERVER_PORT = 1420;

export default defineConfig({
  clearScreen: false,
  server: {
    port: DEV_SERVER_PORT,
    strictPort: true,
    watch: { ignored: ["**/src-tauri/**"] },
  },
  build: {
    target: "safari16",
    rollupOptions: {
      input: {
        proofread: "index.html",
        settings: "settings.html",
        licenses: "licenses.html",
        onboarding: "onboarding.html",
      },
    },
  },
});
