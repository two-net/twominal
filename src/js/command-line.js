// The smart command line (§4.6): Twominal's own editor for the command at the prompt, drawn over
// the grid while the shell waits there (SCL-02). Editing happens here, waiting on nothing, so
// typing is never held up by a lookup (SCL-09). The finished command goes to the shell exactly as
// shown (SCL-04).
//
// After each change the page asks the backend for a suggestion: the most likely whole command
// (SCL-10). It shows dimmed after the cursor while the text still begins it (SCL-12), and is only
// ever taken into the line by the user (SCL-11).
//
// It asks for the line's highlighting too (SCL-20 – SCL-23). Until that comes, the last one is
// drawn moved onto the new text, so typing never waits on it (SCL-09). Invisible and look-alike
// characters are marked here, from the text alone (SCL-24).
//
// ↑ and ↓ move between the lines of a command of several, then step through the history, whose
// match is marked on the line (SCL-41); ⌃R searches the history (SCL-42, history.js).
//
// Keys it does not handle yet hand the line to the shell's own line editor, which goes on with it
// until the next prompt, so nothing is lost before the other features arrive (REL-04).
//
// This module is plain data and pure functions, tested without a window.

import { charWidth } from "./cell-width.js";
import { encodeKey } from "./keys.js";
import { FLAG } from "./terminal-view.js";

const graphemes = new Intl.Segmenter(undefined, { granularity: "grapheme" });

/**
 * Theme colours of the highlighting's styles (SCL-20, SCL-21). terminal-view.js, which defines
 * the flags, imports this module, so flags are named here and looked up when used.
 */
const STYLES = {
  command: { fg: "syntax-command" },
  unknown: { fg: "syntax-error" },
  keyword: { fg: "syntax-keyword" },
  option: { fg: "syntax-option" },
  string: { fg: "syntax-string" },
  variable: { fg: "syntax-variable" },
  operator: { fg: "syntax-operator" },
  comment: { fg: "syntax-comment" },
  // Underlined too, so an error doesn't rely on colour alone.
  error: { fg: "syntax-error", flag: "CURLY_UNDERLINE" },
};
/** Styles that don't spread to text typed after them, which may well be right. */
const KEPT_TO_THEMSELVES = new Set(["unknown", "error"]);
/** The background of the bracket or quote by the cursor, and of its partner (SCL-23). */
const PAIR_BACKGROUND = "match-focused";
/** The background of the text a history step found (SCL-41). */
const MATCH_BACKGROUND = "match";

/** The command being edited: its text, the cursor as an index into it, and a suggestion. */
export class CommandLine {
  constructor(text = "", cursor = text.length) {
    this.text = text;
    this.cursor = cursor;
    /** The whole command last suggested for this line, or "". */
    this.suggested = "";
    /** The last highlighting and the text it is for, or null. */
    this.highlighting = null;
    /** A range marked as a match, and the text it is for, or null. */
    this.marked = null;
  }

  get empty() {
    return this.text === "";
  }

  /** Whether the cursor is on the command's first line, and on its last. */
  get onFirstLine() {
    return this.text.lastIndexOf("\n", this.cursor - 1) < 0;
  }

  get onLastLine() {
    return this.text.indexOf("\n", this.cursor) < 0;
  }

  /**
   * Marks `[start, end]` of the text as it now stands as a match, such as what a history step
   * found (SCL-41); null for none. The mark goes as soon as the text changes.
   */
  mark(range) {
    this.marked = range ? { text: this.text, range } : null;
  }

  /**
   * The rest of the suggested command, shown after the cursor: only while the cursor ends the
   * line and the line still begins the suggestion (SCL-12), else "".
   */
  get suggestion() {
    const { text, suggested } = this;
    if (!text || this.cursor !== text.length || suggested.length <= text.length) return "";
    return suggested.startsWith(text) ? suggested.slice(text.length) : "";
  }

  /** Keeps `command` as the suggestion for this line; "" or null for none. */
  suggest(command) {
    this.suggested = command ?? "";
  }

  /**
   * Keeps the highlighting of `text`, as the backend gives it: `spans` of `[start, end, style]`,
   * `paths` of `[start, end]` and `pairs` of `[openStart, openEnd, closeStart, closeEnd]`.
   */
  highlight({ spans = [], paths = [], pairs = [] }, text) {
    this.highlighting = { text, spans, paths, pairs };
  }

  /**
   * How each character of the line looks, by its index: `{fg, bg, flags}`, or nothing for the
   * default. The last highlighting is moved onto the text as it now stands. A marked match
   * shows while the text is the one it was marked in (SCL-41). The bracket or quote by the cursor
   * lights up with its partner while that highlighting is current (SCL-23), and invisible
   * characters are marked (SCL-24).
   */
  get styles() {
    const { text, highlighting: shown } = this;
    const styles = new Array(text.length);
    const apply = (range, change) => {
      if (!range) return;
      const end = Math.min(range[1], text.length);
      for (let i = Math.max(0, range[0]); i < end; i++) styles[i] = change(styles[i] ?? { fg: -1, bg: -2, flags: 0 });
    };
    if (this.marked?.text === text) {
      apply(this.marked.range, (cell) => ({ ...cell, bg: MATCH_BACKGROUND }));
    }
    if (shown) {
      const edit = shown.text === text ? null : editBetween(shown.text, text);
      const move = (range, grows) => (edit ? moveRange(range, edit, grows) : range);
      for (const [start, end, style] of shown.spans) {
        const look = STYLES[style];
        if (!look) continue;
        const range = move([start, end], !KEPT_TO_THEMSELVES.has(style));
        const flags = look.flag ? FLAG[look.flag] : 0;
        apply(range, (cell) => ({ ...cell, fg: look.fg, flags: cell.flags | flags }));
      }
      for (const [start, end] of shown.paths) {
        apply(move([start, end], false), (cell) => ({ ...cell, flags: cell.flags | FLAG.UNDERLINE }));
      }
      const pair = edit ? null : pairAt(shown.pairs, this.cursor);
      if (pair) {
        for (const range of [pair.slice(0, 2), pair.slice(2)]) {
          apply(range, (cell) => ({ ...cell, bg: PAIR_BACKGROUND }));
        }
      }
    }
    for (const [index, length] of invisibleChars(text)) {
      apply([index, index + length], (cell) => ({ ...cell, flags: cell.flags | FLAG.INVISIBLE }));
    }
    return styles;
  }

  /** Takes the whole suggestion into the line, without running it (SCL-11). */
  accept() {
    this.text += this.suggestion;
    this.cursor = this.text.length;
  }

  /**
   * Takes the suggestion's next word into the line: blanks, then up to the next blank or just
   * past a `/`, so a path comes a directory at a time (SCL-11).
   */
  acceptWord() {
    const word = /^\s*(?:[^\s/]+\/?|\/)/.exec(this.suggestion)?.[0] ?? this.suggestion;
    this.text += word;
    this.cursor = this.text.length;
  }

  /** The text before the cursor, and after it. */
  get before() {
    return this.text.slice(0, this.cursor);
  }

  get after() {
    return this.text.slice(this.cursor);
  }

  clear() {
    this.text = "";
    this.cursor = 0;
    this.suggested = "";
    this.highlighting = null;
    this.marked = null;
  }

  /** Inserts typed or pasted text at the cursor, as `cleanText` leaves it. */
  insert(text) {
    const clean = cleanText(text);
    this.text = this.before + clean + this.after;
    this.cursor += clean.length;
  }

  /**
   * Puts `text`, kept as it is, in place of `start` to `end` (a completion, SCL-31), and the
   * cursor after it.
   */
  replace(start, end, text) {
    this.text = this.text.slice(0, start) + text + this.text.slice(end);
    this.cursor = start + text.length;
  }

  /**
   * Applies one of the edits `keyAction` names. → and End at the end take the suggestion; up and
   * down go to the line above or below in a command of several, at the same column.
   */
  edit(name) {
    const { text, cursor } = this;
    switch (name) {
      case "up":
      case "down": {
        const start = text.lastIndexOf("\n", cursor - 1) + 1;
        const lineEnd = text.indexOf("\n", cursor);
        if (name === "up" ? start === 0 : lineEnd < 0) break;
        const target = name === "up" ? text.lastIndexOf("\n", start - 2) + 1 : lineEnd + 1;
        const targetEnd = text.indexOf("\n", target);
        const column = cellsBetween(text, start, cursor);
        this.cursor = indexAtColumn(text, target, targetEnd < 0 ? text.length : targetEnd, column);
        break;
      }
      case "left":
        this.cursor = previousBoundary(text, cursor);
        break;
      case "right":
        if (this.suggestion) this.accept();
        else this.cursor = nextBoundary(text, cursor);
        break;
      case "acceptWord":
        this.acceptWord();
        break;
      case "home":
        this.cursor = text.lastIndexOf("\n", cursor - 1) + 1;
        break;
      case "end": {
        if (this.suggestion) {
          this.accept();
          break;
        }
        const end = text.indexOf("\n", cursor);
        this.cursor = end < 0 ? text.length : end;
        break;
      }
      case "backspace": {
        const start = previousBoundary(text, cursor);
        this.text = text.slice(0, start) + text.slice(cursor);
        this.cursor = start;
        break;
      }
      case "delete":
        this.text = text.slice(0, cursor) + text.slice(nextBoundary(text, cursor));
        break;
    }
  }
}

/**
 * Text as the command line keeps it: line ends become newlines, and other control characters are
 * dropped, since they would reach the shell as keys rather than text.
 */
export function cleanText(text) {
  return text.replace(/\r\n?/g, "\n").replace(/[\x00-\x08\x0b-\x1f\x7f-\x9f]/g, "");
}

/**
 * The part of `before` an edit replaced to make `after`: `before.slice(start, end)` became
 * `after.slice(start, newEnd)`, and the text around it is the same in both.
 */
function editBetween(before, after) {
  const most = Math.min(before.length, after.length);
  let start = 0;
  while (start < most && before[start] === after[start]) start++;
  let same = 0;
  while (same < most - start && before[before.length - 1 - same] === after[after.length - 1 - same]) same++;
  return { start, end: before.length - same, newEnd: after.length - same };
}

/**
 * A range of the text before `edit`, moved onto the text after it, or null if the edit took all
 * of it. Text typed right after the range joins it when it `grows`.
 */
function moveRange([from, to], { start, end, newEnd }, grows) {
  const shift = newEnd - end;
  if (to <= start) return grows && to === start ? [from, newEnd] : [from, to];
  if (from >= end) return [from + shift, to + shift];
  if (from < start) return to >= end ? [from, to + shift] : [from, grows ? newEnd : start];
  return to > end ? [newEnd, to + shift] : null;
}

/** The pair with a bracket or quote at `cursor`, or else just before it. */
function pairAt(pairs, cursor) {
  const at = (index) =>
    pairs.find(([openStart, openEnd, closeStart, closeEnd]) => {
      return (index >= openStart && index < openEnd) || (index >= closeStart && index < closeEnd);
    });
  return at(cursor) ?? at(cursor - 1) ?? null;
}

// Spaces other than the plain one, and characters that show as nothing: zero-width spaces and
// joiners, direction marks, the soft hyphen, the byte order mark.
const INVISIBLE = /[\u00a0\u00ad\u180e\u2000-\u200f\u2028-\u202f\u205f-\u2064\u2066-\u206f\u3000\ufeff]/;
// Look-alikes of the quotes and dashes the shell reads, as word processors put in.
const LOOK_ALIKE = /[\u2010-\u2015\u2018-\u201f\u2032\u2033\u2212]/;
const PICTOGRAPHIC = /\p{Extended_Pictographic}/u;

/**
 * Where `text` has characters a reader can't see, or can't tell from others: spaces other than
 * the plain one, zero-width and direction marks, and look-alikes of the shell's quotes and dashes
 * (SCL-24). A joiner inside an emoji belongs to it. Returns `[index, length]` of each.
 */
export function invisibleChars(text) {
  const found = [];
  for (const { index, segment } of graphemes.segment(text)) {
    if (!INVISIBLE.test(segment) && !LOOK_ALIKE.test(segment)) continue;
    const emoji = PICTOGRAPHIC.test(segment);
    let at = index;
    for (const char of segment) {
      const joins = emoji && (char === "\u200d" || char === "\u200c");
      if (!joins && (INVISIBLE.test(char) || LOOK_ALIKE.test(char))) found.push([at, char.length]);
      at += char.length;
    }
  }
  return found;
}

/** The start of the character, as the user sees one, before `index`. */
function previousBoundary(text, index) {
  let previous = 0;
  for (const { index: start } of graphemes.segment(text)) {
    if (start >= index) break;
    previous = start;
  }
  return previous;
}

/** How many cells a character, as the user sees one, takes. */
const graphemeWidth = (segment) => Math.max(0, charWidth(segment.codePointAt(0)));

/** How many cells the characters of `text` from `start` to `end` take. */
function cellsBetween(text, start, end) {
  let cells = 0;
  for (const { segment } of graphemes.segment(text.slice(start, end))) cells += graphemeWidth(segment);
  return cells;
}

/**
 * The index of the character `column` cells after `start`, before `end`: the one the column falls
 * on, or `end` when the text is shorter.
 */
function indexAtColumn(text, start, end, column) {
  let cells = 0;
  for (const { index, segment } of graphemes.segment(text.slice(start, end))) {
    const width = graphemeWidth(segment);
    if (cells + width > column) return start + index;
    cells += width;
  }
  return end;
}

/** The start of the character after the one at `index`. */
function nextBoundary(text, index) {
  for (const { index: start, segment } of graphemes.segment(text)) {
    if (start + segment.length > index) return start + segment.length;
  }
  return text.length;
}

/**
 * What a key press does to the command line:
 *
 * - `{ edit }`: an edit done here (see `CommandLine.edit`);
 * - `{ insert }`: text to insert, as if typed;
 * - `{ run: true }`: run the command;
 * - `{ key }`: send a key that leaves the line alone, such as ⌃L clearing the screen;
 * - `{ pass }`: send a key while the line is empty, such as ⌃D ending the shell;
 * - `{ complete }`: complete the word at the cursor (SCL-31), or with the menu open move through
 *   it: 1 for Tab, -1 for ⇧Tab;
 * - `{ step }`: ↑ (-1) or ↓ (1): to the line above or below, else through the history (SCL-41);
 * - `{ search: true }`: search the history (SCL-42);
 * - `{ cancel: true }`: put back the line as typed before stepping through the history;
 * - `{ handOff }`: give the line to the shell's own line editor, then send these bytes;
 * - null: no key for the command line. Typed text arrives through the input element instead, and
 *   ⌘ shortcuts go to the menu.
 *
 * →, ⌃F and End take a suggestion showing at the end of the line, and ⌥→ its next word (SCL-11),
 * whether Option is Meta or not. ⌥Space types a plain space, rather than the no-break space
 * macOS gives it (SCL-24). ⌃P and ⌃N are ↑ and ↓, as in the shell's own line editor; Esc cancels
 * only while stepping through the history.
 *
 * @param {{key: string, code: string, ctrlKey: boolean, altKey: boolean, shiftKey: boolean, metaKey: boolean}} event
 * @param {{appCursor?: boolean, optionAsMeta?: boolean, layout?: Record<string, [string, string]>}} mode
 * @param {{empty: boolean, suggestion?: string, walking?: boolean}} line the line as it stands,
 *   and whether ↑ and ↓ are stepping through the history
 */
export function keyAction(event, mode, line) {
  const { key, ctrlKey: ctrl, altKey: alt, shiftKey: shift, metaKey: cmd } = event;
  const { empty } = line;
  if (cmd) return null;
  if (!ctrl && !alt && !shift) {
    const edit = PLAIN_EDITS[key];
    if (edit) return { edit };
    if (key === "Enter") return { run: true };
    if (key === "ArrowUp") return { step: -1 };
    if (key === "ArrowDown") return { step: 1 };
    if (key === "Escape" && line.walking) return { cancel: true };
  }
  if (key === "Tab" && !ctrl && !alt) return { complete: shift ? -1 : 1 };
  if (alt && !ctrl && !shift && key === "ArrowRight" && line.suggestion) return { edit: "acceptWord" };
  if (alt && !ctrl && event.code === "Space") return { insert: " " };
  if (ctrl && !alt && !cmd) {
    const letter = (/^Key([A-Z])$/.exec(event.code)?.[1] ?? key).toLowerCase();
    const edit = CONTROL_EDITS[letter];
    if (edit) return { edit };
    if (letter === "i" && !shift) return { complete: 1 };
    if (letter === "p" && !shift) return { step: -1 };
    if (letter === "n" && !shift) return { step: 1 };
    if (letter === "r" && !shift) return { search: true };
    if (letter === "l") return { key: "\x0c" };
    if (letter === "d" && empty) return { pass: "\x04" };
  }
  const bytes = encodeKey(event, mode);
  return bytes === null ? null : { handOff: bytes };
}

const PLAIN_EDITS = {
  ArrowLeft: "left",
  ArrowRight: "right",
  Home: "home",
  End: "end",
  Backspace: "backspace",
  Delete: "delete",
};
const CONTROL_EDITS = { a: "home", e: "end", b: "left", f: "right", h: "backspace" };

// Characters the Terminal Core puts several of in one run; anything else is a run of its own.
const PLAIN = /^[\x20-\x7e─-▟]$/;
const TAB_STOP = 8;

/**
 * Lays out `text` from column `col` of a grid `cols` wide, cell by cell as the terminal would draw
 * the shell's line (TERM-06), with runs packed as the Terminal Core packs them, so ligatures and
 * the characters Twominal draws itself look as in output (FNT-09). Long lines wrap; a newline
 * starts a row at column 0; tabs go to the next tab stop.
 *
 * `suggestion` follows the text in runs of its own, flagged `FLAG.SUGGESTION`, for no more than
 * `maxRows` rows in all, so it never runs past the view.
 *
 * `styles` gives the look of the text's characters by index, as `CommandLine.styles` does: runs
 * join only characters that look alike. An invisible character takes a cell of its own, even
 * one of no width, so its mark shows (SCL-24).
 *
 * @returns {{rows: Array<Array<[number, string, number, number, number, number]>>, cursor: [number, number], height: number}}
 *   `rows[i]` is the runs of the i-th row from the first, in the grid's columns; `cursor` is the
 *   cell of index `cursor` in `text`, as `[row, col]` from the first row; `height` counts the
 *   text's rows, the cursor's included. Rows past it hold only the suggestion.
 */
export function layoutCommandLine(text, cursor, col, cols, suggestion = "", maxRows = Infinity, styles = []) {
  cols = Math.max(1, cols);
  /** Cells by row: `{col, text, wide, suggested, style}`. */
  const cells = [[]];
  let row = 0;
  let at = Math.min(col, cols);
  let found = null;
  let suggested = false;
  const here = () => (at >= cols ? [row + 1, 0] : [row, at]);
  const newRow = () => {
    row++;
    at = 0;
    cells.push([]);
  };
  const place = (char, width, style) => {
    if (at + width > cols) newRow();
    cells[row].push({ col: at, text: char, wide: width === 2, suggested, style });
    at += width;
  };
  const lay = (char, style) => {
    if (char === "\n") {
      newRow();
      return;
    }
    if (char === "\t") {
      if (at >= cols) newRow();
      for (let n = TAB_STOP - (at % TAB_STOP); n > 0 && at < cols; n--) place(" ", 1, style);
      return;
    }
    const width = charWidth(char.codePointAt(0));
    if (width < 0) return;
    const last = cells[row].at(-1);
    // A mark joins the character before it, but never across into the suggestion.
    if (width === 0 && style?.flags & FLAG.INVISIBLE) place(char, 1, style);
    else if (width === 0 && last && last.suggested === suggested) last.text += char;
    else place(char, Math.max(width, 1), style);
  };

  let index = 0;
  for (const char of text) {
    if (index === cursor) found = here();
    lay(char, styles[index]);
    index += char.length;
  }
  if (found === null) found = here();
  const height = Math.max(cells.length, found[0] + 1);

  // The suggestion may fill the cursor's row, but adds rows only while the view has them.
  const limit = Math.max(maxRows, height);
  suggested = true;
  for (const char of suggestion) {
    lay(char);
    if (cells.length > limit) break;
  }
  cells.length = Math.min(cells.length, limit);

  const rows = cells.map(packRuns);
  return { rows, cursor: found, height };
}

/** Joins plain cells that look alike into runs, as the Terminal Core sends them. */
function packRuns(cells) {
  const runs = [];
  let open = null;
  for (const cell of cells) {
    const plain = !cell.wide && PLAIN.test(cell.text);
    const { fg = -1, bg = -2, flags: styled = 0 } = cell.style ?? {};
    const flags = (cell.wide ? FLAG.WIDE : 0) | (cell.suggested ? FLAG.SUGGESTION : 0) | styled;
    const alike = open && open[2] === fg && open[3] === bg && open[4] === flags;
    if (plain && alike && open[0] + open[1].length === cell.col) {
      open[1] += cell.text;
      continue;
    }
    const run = [cell.col, cell.text, fg, bg, flags, -1];
    runs.push(run);
    open = plain ? run : null;
  }
  return runs;
}
