// The smart command line (§4.6): Twominal's own editor for the command at the prompt, drawn over
// the grid while the shell waits there (SCL-02). Editing happens here, waiting on nothing, so
// typing is never held up by a lookup (SCL-09). The finished command goes to the shell exactly as
// shown (SCL-04).
//
// After each change the page asks the backend for a suggestion: the most likely whole command
// (SCL-10). It shows dimmed after the cursor while the text still begins it (SCL-12), and is only
// ever taken into the line by the user (SCL-11).
//
// Keys it does not handle yet hand the line to the shell's own line editor, which goes on with it
// until the next prompt, so nothing is lost before the other features arrive (REL-04).
//
// This module is plain data and pure functions, tested without a window.

import { charWidth } from "./cell-width.js";
import { encodeKey } from "./keys.js";
import { FLAG } from "./terminal-view.js";

const graphemes = new Intl.Segmenter(undefined, { granularity: "grapheme" });

/** The command being edited: its text, the cursor as an index into it, and a suggestion. */
export class CommandLine {
  constructor(text = "", cursor = text.length) {
    this.text = text;
    this.cursor = cursor;
    /** The whole command last suggested for this line, or "". */
    this.suggested = "";
  }

  get empty() {
    return this.text === "";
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
  }

  /** Inserts typed or pasted text at the cursor, as `cleanText` leaves it. */
  insert(text) {
    const clean = cleanText(text);
    this.text = this.before + clean + this.after;
    this.cursor += clean.length;
  }

  /** Applies one of the edits `keyAction` names. → and End at the end take the suggestion. */
  edit(name) {
    const { text, cursor } = this;
    switch (name) {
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

/** The start of the character, as the user sees one, before `index`. */
function previousBoundary(text, index) {
  let previous = 0;
  for (const { index: start } of graphemes.segment(text)) {
    if (start >= index) break;
    previous = start;
  }
  return previous;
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
 * - `{ run: true }`: run the command;
 * - `{ key }`: send a key that leaves the line alone, such as ⌃L clearing the screen;
 * - `{ pass }`: send a key while the line is empty, such as ⌃D ending the shell;
 * - `{ handOff }`: give the line to the shell's own line editor, then send these bytes;
 * - null: no key for the command line. Typed text arrives through the input element instead, and
 *   ⌘ shortcuts go to the menu.
 *
 * →, ⌃F and End take a suggestion showing at the end of the line, and ⌥→ its next word (SCL-11),
 * whether Option is Meta or not.
 *
 * @param {{key: string, code: string, ctrlKey: boolean, altKey: boolean, shiftKey: boolean, metaKey: boolean}} event
 * @param {{appCursor?: boolean, optionAsMeta?: boolean, layout?: Record<string, [string, string]>}} mode
 * @param {{empty: boolean, suggestion?: string}} line the line as it stands
 */
export function keyAction(event, mode, line) {
  const { key, ctrlKey: ctrl, altKey: alt, shiftKey: shift, metaKey: cmd } = event;
  const { empty } = line;
  if (cmd) return null;
  if (!ctrl && !alt && !shift) {
    const edit = PLAIN_EDITS[key];
    if (edit) return { edit };
    if (key === "Enter") return { run: true };
  }
  if (alt && !ctrl && !shift && key === "ArrowRight" && line.suggestion) return { edit: "acceptWord" };
  if (ctrl && !alt && !cmd) {
    const letter = (/^Key([A-Z])$/.exec(event.code)?.[1] ?? key).toLowerCase();
    const edit = CONTROL_EDITS[letter];
    if (edit) return { edit };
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
 * @returns {{rows: Array<Array<[number, string, number, number, number, number]>>, cursor: [number, number], height: number}}
 *   `rows[i]` is the runs of the i-th row from the first, in the grid's columns; `cursor` is the
 *   cell of index `cursor` in `text`, as `[row, col]` from the first row; `height` counts the
 *   text's rows, the cursor's included. Rows past it hold only the suggestion.
 */
export function layoutCommandLine(text, cursor, col, cols, suggestion = "", maxRows = Infinity) {
  cols = Math.max(1, cols);
  /** Cells by row: `{col, text, wide, suggested}`. */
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
  const place = (char, width) => {
    if (at + width > cols) newRow();
    cells[row].push({ col: at, text: char, wide: width === 2, suggested });
    at += width;
  };
  const lay = (char) => {
    if (char === "\n") {
      newRow();
      return;
    }
    if (char === "\t") {
      if (at >= cols) newRow();
      for (let n = TAB_STOP - (at % TAB_STOP); n > 0 && at < cols; n--) place(" ", 1);
      return;
    }
    const width = charWidth(char.codePointAt(0));
    if (width < 0) return;
    const last = cells[row].at(-1);
    // A mark joins the character before it, but never across into the suggestion.
    if (width === 0 && last && last.suggested === suggested) last.text += char;
    else place(char, Math.max(width, 1));
  };

  let index = 0;
  for (const char of text) {
    if (index === cursor) found = here();
    index += char.length;
    lay(char);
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

/** Joins plain cells into runs, as the Terminal Core sends them, the suggestion's apart. */
function packRuns(cells) {
  const runs = [];
  let open = null;
  for (const cell of cells) {
    const plain = !cell.wide && PLAIN.test(cell.text);
    const flags = (cell.wide ? FLAG.WIDE : 0) | (cell.suggested ? FLAG.SUGGESTION : 0);
    if (plain && open && open[0] + open[1].length === cell.col && open[4] === flags) {
      open[1] += cell.text;
      continue;
    }
    const run = [cell.col, cell.text, -1, -2, flags, -1];
    runs.push(run);
    open = plain ? run : null;
  }
  return runs;
}
