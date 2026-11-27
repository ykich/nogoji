// What the 「このアプリについて」 section shows. Pure: runs under node --test.
// The version is read from the app config (tauri.conf.json) at run time,
// never written here. The button asks Rust to show nogoji's own read-only
// 「ライセンス」 window (licenses.html); that window loads the text itself.

import { askPort, errorMessage, type Outcome } from "./outcome.ts";

export const APP_NAME = "nogoji";

const VERSION_UNKNOWN = "（バージョンを読み取れませんでした）";

/** "nogoji 0.1.0", or the name with a note when the version could not be read. */
export function nameLine(version: Outcome<string>): string {
  return version.ok ? `${APP_NAME} ${version.value}` : `${APP_NAME}${VERSION_UNKNOWN}`;
}

/** Shown under the button when Rust could not show the window. */
export const LICENSES_UNAVAILABLE = "ライセンスのウィンドウを開けませんでした。";

/** The message, with Rust's reason (or anything else thrown) on the next line. */
export function licensesMessage(error: unknown): string {
  const detail = errorMessage(error);
  return detail === "" ? LICENSES_UNAVAILABLE : `${LICENSES_UNAVAILABLE}\n${detail}`;
}

export interface LicensesView {
  /** The button is off while Rust is asked. */
  busy: boolean;
  error: string | null;
}

export interface LicensesPorts {
  show: () => Promise<Outcome<void>>;
  render: (view: LicensesView) => void;
}

/** Shows the window; a second click while one is asked is ignored. True if Rust showed it. */
export function licensesShower(ports: LicensesPorts): () => Promise<boolean> {
  let busy = false;
  return async () => {
    if (busy) {
      return false;
    }
    busy = true;
    ports.render({ busy: true, error: null });
    const result = await askPort(ports.show);
    busy = false;
    ports.render({ busy: false, error: result.ok ? null : licensesMessage(result.error) });
    return result.ok;
  };
}
