// Renders the side-by-side diff. Builds DOM nodes and sets only
// `textContent`: the text is the user's and is never parsed as HTML.
// Ranges arrive in UTF-16 code units (converted in Rust), so `slice` is exact.

import type { DiffRow, Utf16Range } from "./ipc";

type Side = "left" | "right";

const MARK_CLASS: Record<Side, string> = { left: "mark-del", right: "mark-ins" };
/**
 * An empty range on the left marks where the right side inserted text; on
 * the right, where the left side's text was deleted.
 */
const POINT_LABEL: Record<Side, string> = { left: "ここに挿入", right: "ここから削除" };

/** A line number, or `null` when numbers are off or the cell is blank. */
type LineNo = number | null;

function span(className: string, text: string): HTMLSpanElement {
  const element = document.createElement("span");
  element.className = className;
  element.textContent = text;
  return element;
}

/**
 * One cell. With a line number it gets a muted gutter; the returned
 * `content` is where the text goes.
 */
function cell(className: string, lineNo: LineNo, numbered: boolean): {
  element: HTMLDivElement;
  content: HTMLElement;
} {
  const element = document.createElement("div");
  element.className = `cell ${className}`;
  if (!numbered) {
    return { element, content: element };
  }
  element.classList.add("numbered");
  const content = document.createElement("span");
  element.append(span("line-no", lineNo === null ? "" : String(lineNo)), content);
  return { element, content };
}

function textCell(className: string, text: string, lineNo: LineNo, numbered: boolean): HTMLDivElement {
  const { element, content } = cell(className, lineNo, numbered);
  content.textContent = text;
  return element;
}

function pointMark(side: Side): HTMLSpanElement {
  const mark = span("mark-point", "");
  mark.setAttribute("role", "img");
  mark.setAttribute("aria-label", POINT_LABEL[side]);
  return mark;
}

/** A line with its changed ranges marked; empty ranges become a thin bar. */
function markedCell(
  side: Side,
  text: string,
  ranges: Utf16Range[],
  lineNo: LineNo,
  numbered: boolean,
): HTMLDivElement {
  const { element, content } = cell("changed", lineNo, numbered);
  let position = 0;
  for (const range of ranges) {
    if (range.start > position) {
      content.append(text.slice(position, range.start));
    }
    if (range.start === range.end) {
      content.append(pointMark(side));
    } else {
      content.append(span(MARK_CLASS[side], text.slice(range.start, range.end)));
    }
    position = Math.max(position, range.end);
  }
  if (position < text.length) {
    content.append(text.slice(position));
  }
  return element;
}

function collapsedRow(lines: number): HTMLDivElement {
  const element = document.createElement("div");
  element.className = "collapsed";
  element.textContent = `… ${lines} 行 …`;
  return element;
}

/** The grid items for one row: two cells, or one spanning both columns. */
function rowElements(row: DiffRow, numbered: boolean): HTMLElement[] {
  const n = numbered;
  switch (row.kind) {
    case "unchanged":
      return [
        textCell("same", row.text, row.left_line, n),
        textCell("same", row.text, row.right_line, n),
      ];
    case "changed":
      return [
        markedCell("left", row.left, row.left_ranges, row.left_line, n),
        markedCell("right", row.right, row.right_ranges, row.right_line, n),
      ];
    case "removed":
      return [textCell("removed", row.text, row.left_line, n), textCell("blank", "", null, n)];
    case "added":
      return [textCell("blank", "", null, n), textCell("added", row.text, row.right_line, n)];
    case "collapsed":
      return [collapsedRow(row.lines)];
  }
}

export function renderRows(container: HTMLElement, rows: DiffRow[], numbered: boolean): void {
  const fragment = document.createDocumentFragment();
  for (const row of rows) {
    fragment.append(...rowElements(row, numbered));
  }
  container.replaceChildren(fragment);
}

export function renderNotes(list: HTMLElement, notes: string[]): void {
  const fragment = document.createDocumentFragment();
  for (const note of notes) {
    const item = document.createElement("li");
    item.textContent = note;
    fragment.append(item);
  }
  list.replaceChildren(fragment);
}
