// The completion menu (SCL-32, SCL-36): the candidates for the word at the cursor, in columns, each
// with a short description of what it is. Tab, ⇧Tab and the arrow keys move through them, ↩ takes
// the selected one into the line, and Esc closes the menu. The line keeps what was typed until a
// candidate is taken, so typing goes on filtering the menu.
//
// It shows as an overlay below the command line (UI-04), laid out in cells of the terminal's font.
// The layout and the keys are plain data and pure functions, tested without a window.

import { charWidth } from "./cell-width.js";

/** Cells around each candidate: half a cell of padding on each side, and one between columns. */
const COLUMN_SPACING = 2;
/** Cells between a candidate and its description. */
const GAP = 2;
/** Fewest cells worth giving a description; with less, the name gives way. */
const MIN_DESCRIPTION = 12;

/**
 * What a key does while the menu is open, or null when the menu doesn't take it and it goes to
 * the command line instead, closing the menu unless it edits the word (SCL-32). Candidates run
 * row by row: Tab and → go to the next one, ⇧Tab and ← to the previous one, ↓ and ↑ a row down
 * or up.
 *
 * @param {{key: string, ctrlKey: boolean, altKey: boolean, shiftKey: boolean, metaKey: boolean}} event
 * @returns {{move: number} | {moveRow: number} | {accept: true} | {close: true} | null}
 */
export function menuKeyAction(event) {
  const { key, ctrlKey: ctrl, altKey: alt, shiftKey: shift, metaKey: cmd } = event;
  if (ctrl || alt || cmd) return null;
  if (key === "Tab") return { move: shift ? -1 : 1 };
  if (shift) return null;
  switch (key) {
    case "ArrowRight":
      return { move: 1 };
    case "ArrowLeft":
      return { move: -1 };
    case "ArrowDown":
      return { moveRow: 1 };
    case "ArrowUp":
      return { moveRow: -1 };
    case "Enter":
      return { accept: true };
    case "Escape":
      return { close: true };
  }
  return null;
}

/**
 * The menu's state: the backend's completion of the word from `start` to `end` (in UTF-16 code
 * units), its candidates as `{text, display, description, kind}`, how many there are in all,
 * which is selected, and the first row shown.
 */
export class CompletionMenu {
  constructor(completion) {
    this.items = [];
    this.selected = 0;
    this.top = 0;
    this.update(completion);
  }

  /** Takes the candidates for the word as it now stands, keeping the selection if it's there. */
  update({ start, end, candidates, total }) {
    const chosen = this.items[this.selected]?.text;
    this.start = start;
    this.end = end;
    this.items = candidates;
    this.total = Math.max(total ?? 0, candidates.length);
    this.selected = Math.max(0, candidates.findIndex((item) => item.text === chosen));
  }

  get empty() {
    return this.items.length === 0;
  }

  /** Moves the selection by `delta` candidates, round from the last to the first. */
  move(delta) {
    const count = this.items.length;
    if (count) this.selected = (((this.selected + delta) % count) + count) % count;
  }

  /** Moves the selection `delta` rows down, in a menu `columns` wide, round from bottom to top. */
  moveRow(delta, columns) {
    const count = this.items.length;
    if (!count) return;
    columns = Math.max(1, columns);
    const rows = Math.ceil(count / columns);
    const row = (((Math.floor(this.selected / columns) + delta) % rows) + rows) % rows;
    this.selected = Math.min(row * columns + (this.selected % columns), count - 1);
  }

  /** The selected candidate, as the text that replaces the word, or null. */
  get chosen() {
    const item = this.items[this.selected];
    return item ? { start: this.start, text: item.text } : null;
  }
}

/** How many cells `text` takes. */
export function textWidth(text) {
  let width = 0;
  for (const char of text) width += Math.max(0, charWidth(char.codePointAt(0)));
  return width;
}

/** `text` cut to `width` cells, with an ellipsis where it was cut. */
export function fitText(text, width) {
  if (textWidth(text) <= width) return text;
  if (width <= 0) return "";
  let out = "";
  let used = 0;
  for (const char of text) {
    const next = Math.max(0, charWidth(char.codePointAt(0)));
    if (used + next > width - 1) break;
    out += char;
    used += next;
  }
  return `${out}…`;
}

/** The widths found for each list of candidates, which a menu replaces whole and never changes. */
const widths = new WeakMap();

/**
 * The widest name and description among `items`, in cells, measured once for each list: a menu
 * is laid out again at every move of its selection (PERF-04).
 */
function widest(items) {
  let found = widths.get(items);
  if (!found) {
    found = { names: 0, descriptions: 0 };
    for (const item of items) {
      found.names = Math.max(found.names, textWidth(item.display));
      found.descriptions = Math.max(found.descriptions, textWidth(item.description ?? ""));
    }
    widths.set(items, found);
  }
  return found;
}

/**
 * Lays out `menu` on a grid `cols` cells wide, showing at most `maxRows` rows of candidates
 * (SCL-36). Candidates run row by row in as many columns as fit, every column as wide as the
 * widest candidate and its description, cut to fit when the grid is narrow. Rows scroll so the
 * selection stays in sight, starting from `menu.top`.
 *
 * @returns {{
 *   rows: Array<Array<{index: number, name: string, description: string}>>,
 *   columns: number, width: number, nameWidth: number, top: number, more: number, height: number,
 * }}
 *   `width` is a column's width in cells and `nameWidth` the part of it names take; `more` counts
 *   the candidates not shown, which a line below the rows tells; `height` is the menu's rows, that
 *   line included.
 */
export function layoutMenu(menu, { cols, maxRows }) {
  const { items, selected, total } = menu;
  if (!items.length) {
    return { rows: [], columns: 1, width: 0, nameWidth: 0, top: 0, more: 0, height: 1 };
  }
  const room = Math.max(1, cols - COLUMN_SPACING);
  const { names, descriptions } = widest(items);
  let nameWidth = Math.min(names, room);
  let width = Math.min(room, descriptions ? nameWidth + GAP + descriptions : nameWidth);
  // A narrow grid: names give way to a little description, then descriptions to the names.
  let descriptionWidth = descriptions ? width - nameWidth - GAP : 0;
  if (descriptions && descriptionWidth < Math.min(descriptions, MIN_DESCRIPTION)) {
    descriptionWidth = Math.min(descriptions, MIN_DESCRIPTION, Math.max(0, room - GAP - 1));
    nameWidth = descriptionWidth > 0 ? room - GAP - descriptionWidth : room;
    width = room;
  }
  const columns = Math.max(1, Math.floor(cols / (width + COLUMN_SPACING)));
  const allRows = Math.ceil(items.length / columns);
  const shown = Math.max(1, Math.min(allRows, maxRows));
  const row = Math.floor(selected / columns);
  let top = Math.min(Math.max(0, menu.top ?? 0), allRows - shown);
  if (row < top) top = row;
  if (row >= top + shown) top = row - shown + 1;

  const rows = [];
  for (let r = top; r < top + shown; r++) {
    const cells = [];
    for (let index = r * columns; index < Math.min((r + 1) * columns, items.length); index++) {
      const item = items[index];
      cells.push({
        index,
        name: fitText(item.display, nameWidth),
        description: descriptionWidth > 0 ? fitText(item.description ?? "", descriptionWidth) : "",
      });
    }
    rows.push(cells);
  }
  const visible = rows.reduce((count, cells) => count + cells.length, 0);
  const more = Math.max(0, total - visible);
  return { rows, columns, width, nameWidth, top, more, height: shown + (more ? 1 : 0) };
}

/** The line under the rows that says how many candidates are not shown. */
export function moreText(more) {
  return `and ${more.toLocaleString("en-US")} more`;
}

/**
 * The menu's element. Clicking a candidate picks it; the mouse never takes the keyboard away from
 * the command line.
 */
export class CompletionMenuView {
  /**
   * @param {Document} document
   * @param {{ pick: (index: number) => void }} actions
   */
  constructor(document, { pick }) {
    this.document = document;
    /** Whose menu shows, as its owner says. */
    this.owner = null;
    this.element = document.createElement("div");
    this.element.className = "completion-menu";
    this.element.id = "completions";
    this.element.setAttribute("role", "listbox");
    this.element.setAttribute("aria-label", "Completions");
    this.element.addEventListener("mousedown", (event) => {
      event.preventDefault();
      const item = event.target.closest?.("[data-index]");
      if (item) pick(Number(item.dataset.index));
    });
  }

  /**
   * Draws `menu` as `layout` lays it out. Returns the id of the selected option, for the input
   * to point screen readers to (USA-05), or null.
   */
  render(menu, layout) {
    const doc = this.document;
    const element = this.element;
    element.replaceChildren();
    let selectedId = null;
    element.style.setProperty("--column", layout.width);
    element.style.setProperty("--name", layout.nameWidth);
    element.style.setProperty("--columns", layout.columns);
    if (!layout.rows.length) {
      const empty = doc.createElement("div");
      empty.className = "completion-note";
      empty.textContent = "No matches";
      element.append(empty);
      return null;
    }
    for (const cells of layout.rows) {
      const row = doc.createElement("div");
      row.className = "completion-row";
      for (const cell of cells) {
        const item = doc.createElement("div");
        item.className = `completion-item kind-${menu.items[cell.index].kind}`;
        item.setAttribute("role", "option");
        item.dataset.index = cell.index;
        // By its place in the list, so the id changes as the selection moves, and a screen
        // reader says which of how many it is though only some show.
        item.id = `completion-option-${cell.index}`;
        item.setAttribute("aria-setsize", String(menu.total ?? menu.items.length));
        item.setAttribute("aria-posinset", String(cell.index + 1));
        const selected = cell.index === menu.selected;
        item.setAttribute("aria-selected", String(selected));
        if (selected) selectedId = item.id;
        const name = doc.createElement("span");
        name.className = "completion-name";
        name.textContent = cell.name;
        item.append(name);
        if (cell.description) {
          const description = doc.createElement("span");
          description.className = "completion-description";
          description.textContent = cell.description;
          item.append(description);
        }
        row.append(item);
      }
      element.append(row);
    }
    if (layout.more) {
      const more = doc.createElement("div");
      more.className = "completion-note";
      more.textContent = moreText(layout.more);
      element.append(more);
    }
    return selectedId;
  }
}
