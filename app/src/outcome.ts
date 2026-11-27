// The result of a call into Rust, shared by the windows. Pure: runs under
// node --test. Pure modules import it as "./outcome.ts" (node needs the
// extension); the rest reach errorMessage through ipc.ts.

export type Outcome<T> = { ok: true; value: T } | { ok: false; error: unknown };

/** Text for anything thrown: a string as is, an Error's message, or its String(). */
export function errorMessage(error: unknown): string {
  if (typeof error === "string") {
    return error;
  }
  if (error instanceof Error) {
    return error.message;
  }
  return String(error);
}

/** Runs a call (e.g. `invoke`); what it throws becomes a failed outcome. */
export async function settle<T>(call: () => Promise<T>): Promise<Outcome<T>> {
  try {
    return { ok: true, value: await call() };
  } catch (error) {
    return { ok: false, error };
  }
}

/** Asks a port that already answers with an outcome; a port that throws counts as a failure. */
export async function askPort<T>(port: () => Promise<Outcome<T>>): Promise<Outcome<T>> {
  try {
    return await port();
  } catch (error) {
    return { ok: false, error };
  }
}
