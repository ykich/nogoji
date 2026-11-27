// The editor's 「この修正を記録する」 checkbox. Saving goes through Rust,
// which writes config.toml, so the state is the same after a restart.
//
// The checkbox starts unchecked and disabled (index.html) until the saved
// state is loaded, so nothing is recorded before then and an early click
// cannot be overwritten by the load.
//
// ⌘Enter sends what the checkbox shows, not what was saved: a failed or
// late save can never record text the user chose not to record.

import { invoke } from "@tauri-apps/api/core";
import { COMMAND, errorMessage, requireElement } from "./ipc";
import { toggleAfterLoad, type LoadResult } from "./record-choice";

const checkbox = requireElement<HTMLInputElement>("record-edits");

/** Why the saved state could not be loaded; shown each time the editor opens. */
let loadProblem: string | null = null;

/** What ⌘Enter uses right now. */
export function recordEdits(): boolean {
  return checkbox.checked;
}

export function toggleProblem(): string | null {
  return loadProblem;
}

async function load(): Promise<LoadResult> {
  try {
    return { ok: true, value: await invoke<boolean>(COMMAND.proofreadRecordEdits) };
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
  checkbox.addEventListener("change", () => {
    onChange();
    invoke<boolean>(COMMAND.proofreadSetRecordEdits, { enabled: checkbox.checked }).catch(
      (error: unknown) => onError(errorMessage(error)),
    );
  });
  const state = toggleAfterLoad(await load());
  checkbox.checked = state.checked;
  checkbox.disabled = state.disabled;
  loadProblem = state.problem;
  onChange();
  if (state.problem !== null) {
    onError(state.problem);
  }
}
