// The editor's 「この修正を記録する」 checkbox. Saving goes through Rust,
// which writes config.toml, so the state is the same after a restart.
//
// The checkbox exists only with `feedback_enabled = true` in config.toml.
// It starts hidden, unchecked and disabled (index.html) until the saved
// state is loaded, so nothing is recorded before then and an early click
// cannot be overwritten by the load. Without feedback it stays hidden and
// is never saved.
//
// ⌘Enter sends what the checkbox shows, not what was saved: a failed or
// late save can never record text the user chose not to record.

import { invoke } from "@tauri-apps/api/core";
import { COMMAND, errorMessage, requireElement } from "./ipc";
import { toggleAfterLoad, type LoadResult, type RecordSetting, type ToggleState } from "./record-choice";

const label = requireElement<HTMLElement>("record-edits-label");
const checkbox = requireElement<HTMLInputElement>("record-edits");

/** As in index.html until the load ends. */
let loaded: ToggleState = { shown: false, checked: false, disabled: true, problem: null };

/** The checkbox right now (what ⌘Enter and the texts use). */
export function recordToggle(): ToggleState {
  return { ...loaded, checked: checkbox.checked };
}

/** Why the saved state could not be loaded; shown each time the editor opens. */
export function toggleProblem(): string | null {
  return loaded.problem;
}

async function load(): Promise<LoadResult> {
  try {
    return { ok: true, value: await invoke<RecordSetting>(COMMAND.proofreadRecordEdits) };
  } catch (error) {
    return { ok: false, message: errorMessage(error) };
  }
}

/**
 * Loads the saved state. `onChange` re-renders the texts; `onError` shows a
 * problem in the editor. The checkbox is not flipped back when a save fails.
 */
export async function initRecordToggle(
  onChange: () => void,
  onError: (message: string) => void,
): Promise<void> {
  loaded = toggleAfterLoad(await load());
  checkbox.checked = loaded.checked;
  checkbox.disabled = loaded.disabled;
  label.hidden = !loaded.shown;
  // Marks the end of the load (the page tests wait for it).
  label.dataset.loaded = "true";
  if (loaded.shown) {
    checkbox.addEventListener("change", () => {
      onChange();
      invoke<boolean>(COMMAND.proofreadSetRecordEdits, { enabled: checkbox.checked }).catch(
        (error: unknown) => onError(errorMessage(error)),
      );
    });
  }
  onChange();
  if (loaded.problem !== null) {
    onError(loaded.problem);
  }
}
