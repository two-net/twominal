// The command history at the prompt (SCL-40 – SCL-47). The history itself is the backend's, one
// for every tab and window (SCL-40).
//
// ↑ and ↓ walk through the commands that hold the text typed so far, those run in the tab first,
// then the others, each newest first and shown in the line with the typed text marked (SCL-41);
// Esc puts the line back as it was typed. ⌃R opens history search: a list below the command line,
// newest first, telling where and when each command ran (SCL-42). What is typed in the line
// filters it; ↑ and ↓ move through it, ↩ takes the selected command into the line without running
// it, and ⇧⌦ or ⌘⌫ deletes it from the history (SCL-44). It shows as an overlay below the command
// line (UI-04), in cells of the terminal's font.
//
// The state, the keys and the layout are plain data and pure functions, tested without a window.

import { charWidth } from "./cell-width.js";
import { moreText, textWidth } from "./completion-menu.js";

/** Commands asked for when the search opens; more come as the selection nears the last. */
const FIRST_LIMIT = 100;
/** The most the backend sends (`MAX_SEARCH`). */
const MAX_LIMIT = 2000;
/** How near the last command the selection gets before more are asked for. */
const MORE_MARGIN = 10;
/** Cells of padding around the list's rows. */
const PADDING = 2;
/** Cells between a command and where and when it ran. */
const GAP = 2;
/** Fewest cells worth giving a command; with less, where and when it ran give way. */
const MIN_COMMAND = 16;

/**
 * A walk back through the history with ↑, and forward again with ↓ (SCL-41): the line as typed,
 * the commands found so far, in the order ↑ shows them, and which of them shows. The backend finds
 * one more at a time, each past the place of the last: the tab's own commands, newest first, then
 * the others.
 */
export class HistoryWalk {
  constructor(text, cursor) {
    /** What the found commands hold. */
    this.query = text;
    /** The line as typed, to put back. */
    this.original = { text, cursor };
    /** The commands found, as `{cmd, place}`; only the backend reads a place. */
    this.found = [];
    /** Which of them shows; -1 while the line shows as typed. */
    this.index = -1;
    /** There is no older command holding the query. */
    this.exhausted = false;
    /** An older command is being looked for. */
    this.pending = false;
    /** The text the line shows, while the walk lasts. */
    this.shown = text;
  }

  /**
   * ↑: `{cmd}`, the next older command, when it was found before; `{fetch}` when the backend must
   * look for it, past the place `fetch` (null for the first); null when there is none.
   */
  older() {
    if (this.index + 1 < this.found.length) {
      this.index++;
      return { cmd: this.found[this.index].cmd };
    }
    if (this.exhausted) return null;
    return { fetch: this.found.at(-1)?.place ?? null };
  }

  /** Takes what the backend found for `fetch`: the command to show, or null when there are none. */
  add(step) {
    if (!step) {
      this.exhausted = true;
      return null;
    }
    this.found.push(step);
    this.index = this.found.length - 1;
    return step.cmd;
  }

  /** ↓: `{cmd}`, the next newer command, or `{text, cursor}`, the line as typed, past the newest. */
  newer() {
    if (this.index < 0) return null;
    this.index--;
    return this.index < 0 ? { ...this.original } : { cmd: this.found[this.index].cmd };
  }

  /** Where `cmd` holds the query, as `[start, end]`, or null. */
  matchRange(cmd) {
    if (!this.query) return null;
    const at = cmd.indexOf(this.query);
    return at < 0 ? null : [at, at + this.query.length];
  }
}

/**
 * History search (SCL-42): the commands found for the line as typed, as the backend gives them
 * (`{cmd, dir, time, ranges}`), how many match in all, which is selected, the first row shown,
 * and how many to ask for.
 */
export class HistorySearch {
  constructor() {
    this.query = null;
    this.items = [];
    this.total = 0;
    this.selected = 0;
    this.top = 0;
    this.limit = FIRST_LIMIT;
  }

  /**
   * Takes the commands found for `query`. For the same query, as when the history changed, the
   * selection stays on its command if it is still there; for a new one, it goes to the best.
   */
  update({ items, total }, query) {
    const chosen = this.chosen;
    const same = query === this.query;
    this.query = query;
    this.items = items;
    this.total = Math.max(total ?? 0, items.length);
    const at = same ? items.findIndex((item) => item.cmd === chosen) : -1;
    if (at >= 0) this.selected = at;
    else this.selected = same ? Math.min(this.selected, Math.max(0, items.length - 1)) : 0;
    if (!same) this.top = 0;
  }

  get empty() {
    return this.items.length === 0;
  }

  /** Moves the selection by `delta` commands, stopping at the newest and the oldest found. */
  move(delta) {
    this.selected = Math.min(Math.max(0, this.selected + delta), Math.max(0, this.items.length - 1));
  }

  /** The selected command, or null. */
  get chosen() {
    return this.items[this.selected]?.cmd ?? null;
  }

  /** Takes `cmd` out of the list, as when it is deleted from the history. */
  remove(cmd) {
    const before = this.items.length;
    this.items = this.items.filter((item) => item.cmd !== cmd);
    this.total = Math.max(this.items.length, this.total - (before - this.items.length));
    this.move(0);
  }

  /**
   * Whether to ask for more commands: the selection nears the last of a full answer, and more
   * match. Asking doubles `limit`.
   */
  get wantsMore() {
    const { items, total, limit, selected } = this;
    return items.length < total && items.length >= limit && limit < MAX_LIMIT && selected >= items.length - MORE_MARGIN;
  }

  askMore() {
    this.limit = Math.min(this.limit * 2, MAX_LIMIT);
  }
}

/**
 * What a key does while history search is open, or null when it goes to the command line
 * instead: editing the line filters the list, and any other key closes it first (SCL-42).
 * ↑ and ⌃P go to newer commands, ↓, ⌃N and ⌃R to older ones; Page Up and Page Down move a page.
 *
 * @param {{key: string, code: string, ctrlKey: boolean, altKey: boolean, shiftKey: boolean, metaKey: boolean}} event
 * @returns {{move: number} | {page: number} | {accept: true} | {close: true} | {remove: true} | null}
 */
export function searchKeyAction(event) {
  const { key, ctrlKey: ctrl, altKey: alt, shiftKey: shift, metaKey: cmd } = event;
  if (cmd) return !ctrl && !alt && !shift && key === "Backspace" ? { remove: true } : null;
  if (alt) return null;
  if (ctrl) {
    if (shift) return null;
    const letter = (/^Key([A-Z])$/.exec(event.code ?? "")?.[1] ?? key).toLowerCase();
    if (letter === "p") return { move: -1 };
    if (letter === "n" || letter === "r") return { move: 1 };
    if (letter === "g" || letter === "c") return { close: true };
    return null;
  }
  if (shift) return key === "Delete" ? { remove: true } : null;
  switch (key) {
    case "ArrowUp":
      return { move: -1 };
    case "ArrowDown":
      return { move: 1 };
    case "PageUp":
      return { page: -1 };
    case "PageDown":
      return { page: 1 };
    case "Enter":
      return { accept: true };
    case "Escape":
      return { close: true };
  }
  return null;
}

/**
 * When something happened, `time` seconds since 1970, seen at `now`: "just now", minutes, hours
 * or days ago, then the date. Unknown (0) is "".
 */
export function relativeTime(time, now) {
  if (!time) return "";
  const ago = Math.max(0, now - time);
  if (ago < 60) return "just now";
  if (ago < 3600) return `${Math.floor(ago / 60)}m ago`;
  if (ago < 86400) return `${Math.floor(ago / 3600)}h ago`;
  if (ago < 7 * 86400) return `${Math.floor(ago / 86400)}d ago`;
  const date = new Date(time * 1000);
  const options = { month: "short", day: "numeric" };
  if (date.getFullYear() !== new Date(now * 1000).getFullYear()) options.year = "numeric";
  return date.toLocaleDateString("en-US", options);
}

/** A command on one row: each line end shows as ↵, a tab as a space, so offsets still line up. */
export function oneLine(cmd) {
  return cmd.replace(/\n/g, "↵").replace(/\t/g, " ");
}

/**
 * `text` cut to `width` cells, with an ellipsis where it was cut, as runs of `[text, matched]`:
 * matched inside `ranges`, `[start, end]` in UTF-16 code units.
 */
export function matchRuns(text, ranges, width) {
  const cut = textWidth(text) > width;
  const room = cut ? width - 1 : width;
  const runs = [];
  const add = (piece, matched) => {
    const last = runs.at(-1);
    if (last && last[1] === matched) last[0] += piece;
    else runs.push([piece, matched]);
  };
  let used = 0;
  let index = 0;
  for (const char of text) {
    const cells = Math.max(0, charWidth(char.codePointAt(0)));
    if (used + cells > room) break;
    add(char, ranges.some(([start, end]) => index >= start && index < end));
    used += cells;
    index += char.length;
  }
  if (cut && width > 0) add("…", false);
  return runs;
}

/**
 * Lays out `search` on a grid `cols` cells wide, showing at most `maxRows` commands, a row each,
 * scrolled so the selection stays in sight from `search.top`. Each row has the command, cut to
 * fit, and where and when it ran on the right, given up when the grid is narrow. `now` is in
 * seconds since 1970.
 *
 * @returns {{
 *   rows: Array<{index: number, runs: Array<[string, boolean]>, meta: string}>,
 *   width: number, top: number, more: number, height: number,
 * }}
 *   `width` is a row's width in cells; `more` counts the commands not shown, which a line below
 *   the rows tells; `height` is the list's rows, that line included.
 */
export function layoutSearch(search, { cols, maxRows, now }) {
  const { items, selected, total } = search;
  const width = Math.max(1, cols - PADDING);
  if (!items.length) return { rows: [], width, top: 0, more: 0, height: 1 };
  const shown = Math.max(1, Math.min(items.length, maxRows));
  let top = Math.min(Math.max(0, search.top ?? 0), items.length - shown);
  if (selected < top) top = selected;
  if (selected >= top + shown) top = selected - shown + 1;

  const visible = items.slice(top, top + shown);
  const metas = visible.map((item) => [item.dir, relativeTime(item.time, now)].filter(Boolean).join(" · "));
  const metaWidth = Math.max(0, ...metas.map(textWidth));
  const withMeta = metaWidth > 0 && width - GAP - metaWidth >= MIN_COMMAND;
  const commandWidth = withMeta ? width - GAP - metaWidth : width;
  const rows = visible.map((item, i) => ({
    index: top + i,
    runs: matchRuns(oneLine(item.cmd), item.ranges ?? [], commandWidth),
    meta: withMeta ? metas[i] : "",
  }));
  const more = Math.max(0, total - shown);
  return { rows, width, top, more, height: shown + (more ? 1 : 0) };
}

/**
 * The list's element. Clicking a command takes it; the mouse never takes the keyboard away from
 * the command line.
 */
export class HistorySearchView {
  /**
   * @param {Document} document
   * @param {{ pick: (index: number) => void }} actions
   */
  constructor(document, { pick }) {
    this.document = document;
    /** Whose search shows, as its owner says. */
    this.owner = null;
    this.element = document.createElement("div");
    this.element.className = "history-search";
    this.element.id = "history-results";
    this.element.setAttribute("role", "listbox");
    this.element.setAttribute("aria-label", "History");
    this.element.addEventListener("mousedown", (event) => {
      event.preventDefault();
      const item = event.target.closest?.("[data-index]");
      if (item) pick(Number(item.dataset.index));
    });
  }

  /**
   * Draws `search` as `layout` lays it out. Returns the id of the selected option, for the input
   * to point screen readers to (USA-05), or null.
   */
  render(search, layout) {
    const doc = this.document;
    const element = this.element;
    element.replaceChildren();
    element.style.setProperty("--width", layout.width);
    let selectedId = null;
    if (!layout.rows.length) {
      element.append(note(doc, "No matches"));
      return null;
    }
    for (const row of layout.rows) {
      const item = doc.createElement("div");
      item.className = "history-item";
      item.setAttribute("role", "option");
      item.dataset.index = row.index;
      // By its place among the matches, which only some of show (USA-05).
      item.id = `history-option-${row.index}`;
      item.setAttribute("aria-setsize", String(search.total));
      item.setAttribute("aria-posinset", String(row.index + 1));
      const selected = row.index === search.selected;
      item.setAttribute("aria-selected", String(selected));
      if (selected) selectedId = item.id;
      const command = doc.createElement("span");
      command.className = "history-command";
      for (const [text, matched] of row.runs) {
        if (!matched) {
          command.append(text);
          continue;
        }
        const match = doc.createElement("span");
        match.className = "history-match";
        match.textContent = text;
        command.append(match);
      }
      item.append(command);
      if (row.meta) {
        const meta = doc.createElement("span");
        meta.className = "history-meta";
        meta.textContent = row.meta;
        item.append(meta);
      }
      element.append(item);
    }
    if (layout.more) element.append(note(doc, moreText(layout.more)));
    return selectedId;
  }
}

function note(doc, text) {
  const element = doc.createElement("div");
  element.className = "history-note";
  element.textContent = text;
  return element;
}
