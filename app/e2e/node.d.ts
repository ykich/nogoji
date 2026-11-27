// The small part of Node the page tests use outside the browser. Declared
// here instead of adding @types/node (as test-types/ does for node --test).

declare module "node:fs" {
  export function readFileSync(path: string, encoding: "utf8"): string;
}

interface ImportMeta {
  /** The folder of the current module (Node 20.11+). */
  readonly dirname: string;
}
