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
// Space after an abbreviation asks the backend whether it expands there, which only the shell's
// syntax can say (SCL-50, ARC-05); the answer comes at once and is put on the line, where ⌘Z
// takes it back (SCL-51). ⇧Space types a space that expands nothing. Every change is a step that
// undo and redo go through: typing a word at a time, deleting a run at a time, everything else
// one change at a time (SCL-60).
//
// The standard editing keys move and delete by character, word and line; what ⌃W, ⌥⌫, ⌃U and ⌃K
// delete goes to a kill ring that ⌃Y yanks from (SCL-60). A word, here as for ⌥→ taking a
// suggestion's next word, runs up to the next blank or just past a `/`, so a path goes a
// directory at a time. ⌥↩ starts a new line (SCL-61), and ⌥S toggles `sudo` (SCL-62).
//
// Keys it does not handle hand the line to the shell's own line editor, which goes on with it
// until the next prompt, so nothing is lost (REL-04).
//
// With Vim keys on (VIM-01), vim.js edits the same line: Normal and Visual mode rest the cursor
// on a character (`onChar`), Visual mode's selection is drawn here (`select`), and a change
// made of several steps, such as a whole insert, is one for undo (`squash`).
//
// This module is plain data and pure functions, tested without a window.

import { charWidth } from "./cell-width.js";
import { encodeKey, metaChar } from "./keys.js";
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
/** The background of Vim's Visual mode selection (VIM-02). */
const SELECTION_BACKGROUND = "selection";
/** How many steps undo goes back. */
const UNDO_STEPS = 100;
/** How many kills the kill ring keeps. */
const KILLS = 16;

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
    /** The states undo goes back to, and those redo goes forward to: `{text, cursor}`. */
    this.undos = [];
    this.redos = [];
    /** The step more typing or deleting joins: its kind, and the text and cursor it left. */
    this.group = null;
    /** Words a Space asked to expand, not answered yet: the text up to the space, and the end. */
    this.pending = [];
    /** Text deleted by ⌃W, ⌥⌫, ⌃U and ⌃K, oldest first, for ⌃Y; kept from prompt to prompt. */
    this.kills = [];
    /** The text and cursor the last kill left, so the next one straight after joins it. */
    this.killed = null;
    /** A range selected in Vim's Visual mode, and the text it is for, or null. */
    this.selected = null;
    /**
     * Whether the cursor rests on a character rather than between two, as in Vim's Normal and
     * Visual modes: on the last one, it is at the end for the suggestion (VIM-08).
     */
    this.onChar = false;
  }

  get empty() {
    return this.text === "";
  }

  /**
   * What a command line moving with its tab to another window keeps (USA-02): the line, its
   * undo and redo, and what ⌃Y yanks. Suggestions and highlighting are asked for again.
   */
  toState() {
    const copy = (states) => states.map(({ text, cursor }) => ({ text, cursor }));
    return {
      text: this.text,
      cursor: this.cursor,
      undos: copy(this.undos),
      redos: copy(this.redos),
      kills: [...this.kills],
    };
  }

  /** The command line `toState` gave. */
  static fromState(state) {
    const line = new CommandLine(state?.text ?? "", state?.cursor);
    line.cursor = Math.max(0, Math.min(line.text.length, Number(line.cursor) || 0));
    const states = (list) =>
      (Array.isArray(list) ? list : [])
        .filter((step) => typeof step?.text === "string")
        .map(({ text, cursor }) => ({ text, cursor: Math.max(0, Math.min(text.length, Number(cursor) || 0)) }));
    line.undos = states(state?.undos);
    line.redos = states(state?.redos);
    line.kills = (Array.isArray(state?.kills) ? state.kills : []).filter((kill) => typeof kill === "string");
    return line;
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

  /** Selects `[start, end]` of the text as it now stands, as Vim's Visual mode does; null for none. */
  select(range) {
    this.selected = range ? { text: this.text, range } : null;
  }

  /**
   * Where the cursor rests in Vim's Normal mode: on the character it is on, or the last one of
   * its line when it is past them, unless the line is empty.
   */
  restingCursor() {
    const { text, cursor } = this;
    const start = cursor <= 0 ? 0 : text.lastIndexOf("\n", cursor - 1) + 1;
    const next = text.indexOf("\n", start);
    const end = next < 0 ? text.length : next;
    return cursor < end || end === start ? cursor : previousBoundary(text, end);
  }

  /** Where undo stands now, for `squash`. */
  checkpoint() {
    return this.undos.length;
  }

  /** Makes every step since `checkpoint` gave `mark` one, which undo takes back at once. */
  squash(mark) {
    if (this.undos.length > mark + 1) this.undos.splice(mark + 1);
    this.group = null;
  }

  /**
   * The rest of the suggested command, shown after the cursor: only while the cursor ends the
   * line, or rests on its last character (VIM-08), and the line still begins the suggestion
   * (SCL-12), else "".
   */
  get suggestion() {
    const { text, suggested, cursor } = this;
    if (!text || suggested.length <= text.length) return "";
    const atEnd = cursor === text.length || (this.onChar && nextBoundary(text, cursor) === text.length);
    if (!atEnd) return "";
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
    if (this.selected?.text === text) {
      apply(this.selected.range, (cell) => ({ ...cell, bg: SELECTION_BACKGROUND }));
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
    const word = WORD_AFTER.exec(this.suggestion)?.[0] ?? this.suggestion;
    this.text += word;
    this.cursor = this.text.length;
  }

  /**
   * The text before the cursor and after it as they now stand, kept to give the shell's own line
   * editor should a step of the smart command line fail partway (REL-04).
   */
  snapshot() {
    return { before: this.before, after: this.after };
  }

  /** The text before the cursor, and after it. */
  get before() {
    return this.text.slice(0, this.cursor);
  }

  get after() {
    return this.text.slice(this.cursor);
  }

  /**
   * Empties the line for a new command: nothing to undo, nothing waiting to expand. The kill ring
   * stays, as the shell's own does.
   */
  clear() {
    this.text = "";
    this.cursor = 0;
    this.suggested = "";
    this.highlighting = null;
    this.marked = null;
    this.undos = [];
    this.redos = [];
    this.group = null;
    this.pending = [];
    this.killed = null;
    this.selected = null;
  }

  /** Puts the cursor at `index`, as a click does (SCL-60): a move, taking no suggestion. */
  moveTo(index) {
    const to = Math.max(0, Math.min(index, this.text.length));
    record(this, null, false, () => {
      this.cursor = to;
    });
  }

  /**
   * Puts `sudo ` before the command, or takes it away if it is there already (SCL-62). On an
   * empty line it goes before `previous`, the last command run, which takes the line's place. The
   * cursor stays on the same character. One undo step.
   */
  toggleSudo(previous = "") {
    record(this, null, false, () => {
      if (this.empty) {
        if (!previous) return;
        this.text = cleanText(previous);
        this.cursor = this.text.length;
      }
      const lead = /^\s*/.exec(this.text)[0].length;
      const sudo = /^sudo(?:[ \t]+|$)/.exec(this.text.slice(lead))?.[0];
      if (sudo) {
        this.text = this.text.slice(0, lead) + this.text.slice(lead + sudo.length);
        if (this.cursor >= lead + sudo.length) this.cursor -= sudo.length;
        else if (this.cursor > lead) this.cursor = lead;
      } else {
        this.text = this.text.slice(0, lead) + "sudo " + this.text.slice(lead);
        if (this.cursor >= lead) this.cursor += "sudo ".length;
      }
    });
  }

  /**
   * Deletes `start` to `end` into the kill ring, as a step of its own. A kill straight after
   * another joins it, in the order the text stood, so ⌃Y brings both back at once.
   */
  kill(start, end) {
    if (start >= end) return;
    const text = this.text.slice(start, end);
    const joins = this.killed?.text === this.text && this.killed.cursor === this.cursor && this.kills.length > 0;
    if (joins) {
      const last = this.kills.length - 1;
      this.kills[last] = end <= this.cursor ? text + this.kills[last] : this.kills[last] + text;
    } else {
      this.kills.push(text);
      if (this.kills.length > KILLS) this.kills.shift();
    }
    record(this, null, false, () => {
      this.text = this.text.slice(0, start) + this.text.slice(end);
      this.cursor = start;
    });
    this.killed = { text: this.text, cursor: this.cursor };
  }

  /** Puts back the latest kill at the cursor, as a step of its own (SCL-60). */
  yank() {
    const text = this.kills.at(-1);
    if (!text) return;
    record(this, null, false, () => {
      this.text = this.before + text + this.after;
      this.cursor += text.length;
    });
  }

  /**
   * Inserts typed or pasted text at the cursor, as `cleanText` leaves it. Typing joins the step
   * being typed, so undo takes back a word at a time: a blank after a word starts the next one.
   * A paste is a step of its own.
   */
  insert(text, { paste = false } = {}) {
    const clean = cleanText(text);
    const startsWord = /^\s/.test(clean) && /\S$/.test(this.before);
    record(this, paste ? null : "type", startsWord, () => {
      this.text = this.before + clean + this.after;
      this.cursor += clean.length;
    });
  }

  /**
   * Puts `text`, kept as it is, in place of `start` to `end` (a completion, SCL-31), and the
   * cursor after it. The steps of one `kind` join: "walk" makes a walk through the history one.
   */
  replace(start, end, text, kind = null) {
    record(this, kind, false, () => {
      this.text = this.text.slice(0, start) + text + this.text.slice(end);
      this.cursor = start + text.length;
    });
  }

  /**
   * Puts an abbreviation's expansion `text` in place of `start` to `end` (SCL-50), as a step of
   * its own, so undo brings back the abbreviation as typed (SCL-51). What was typed after the
   * word since stays, and so does the cursor among it. Other answers for the word are moot.
   */
  expand(start, end, text) {
    this.pending = this.pending.filter((asked) => asked.end !== end);
    record(this, null, false, () => {
      this.text = this.text.slice(0, start) + text + this.text.slice(end);
      if (this.cursor >= end) this.cursor += text.length - (end - start);
      else if (this.cursor > start) this.cursor = start + text.length;
    });
  }

  /**
   * Notes that a Space has asked whether the word ending at `end` expands. Returns what to give
   * `settle` with the answer.
   */
  awaitExpansion(end) {
    const asked = { prefix: this.text.slice(0, end + 1), end };
    this.pending.push(asked);
    return asked;
  }

  /**
   * Takes the answer to `asked`: the expansion `{start, end, text}`, by the text as it was asked
   * about, or null. It goes on the line only while the text still starts as it did, up to the
   * space after the word. Returns whether it did.
   */
  settle(asked, found) {
    const index = this.pending.indexOf(asked);
    if (index < 0) return false;
    this.pending.splice(index, 1);
    if (!found || !this.text.startsWith(asked.prefix)) return false;
    this.expand(found.start, found.end, found.text);
    return true;
  }

  /**
   * Where the words a Space asked about end, for those not answered yet and still where they
   * were: ↩ has them expanded with the command (SCL-50).
   */
  get pendingEnds() {
    return this.pending.filter((asked) => this.text.startsWith(asked.prefix)).map((asked) => asked.end);
  }

  /** Goes back a step (SCL-60). Returns whether there was one. */
  undo() {
    return travel(this, this.undos, this.redos);
  }

  /** Goes forward a step that undo went back. Returns whether there was one. */
  redo() {
    return travel(this, this.redos, this.undos);
  }

  /**
   * Applies one of the edits `keyAction` names. → and End at the end take the suggestion; up and
   * down go to the line above or below in a command of several, at the same column. Deleting
   * joins the step being deleted; taking a suggestion is a step of its own, as is each kill.
   * ⌃U and ⌃K kill to the ends of the cursor's line, and at an end take the line break, as the
   * shell's own line editors do.
   */
  edit(name) {
    const { text, cursor } = this;
    switch (name) {
      case "newline":
        return this.insert("\n");
      case "killWordBack":
        return this.kill(wordStart(text, cursor), cursor);
      case "killLineStart": {
        const start = text.lastIndexOf("\n", cursor - 1) + 1;
        return this.kill(start === cursor ? Math.max(0, cursor - 1) : start, cursor);
      }
      case "killLineEnd": {
        const end = text.indexOf("\n", cursor);
        return this.kill(cursor, end < 0 ? text.length : end === cursor ? end + 1 : end);
      }
      case "yank":
        return this.yank();
    }
    const deletes = name === "backspace" || name === "delete";
    record(this, deletes ? "delete" : null, false, () => {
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
        case "wordLeft":
          this.cursor = wordStart(text, cursor);
          break;
        case "wordRight":
          this.cursor = wordEnd(text, cursor);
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
    });
  }
}

// A word: a run up to the next blank or just past a `/`, or a lone `/`, after any blanks. ⌥→
// takes a suggestion's words so too (SCL-11).
const WORD_AFTER = /^\s*(?:[^\s/]+\/?|\/)/;
const WORD_BEFORE = /(?:[^\s/]+\/?|\/)\s*$/;

/** Where the word before `index` starts, past the blanks after it. */
function wordStart(text, index) {
  return WORD_BEFORE.exec(text.slice(0, index))?.index ?? 0;
}

/** Where the word after `index` ends, past the blanks before it. */
function wordEnd(text, index) {
  return index + (WORD_AFTER.exec(text.slice(index))?.[0].length ?? text.length - index);
}

/**
 * Makes what `change` does to `line` a step that undo takes back. A change of the same `kind`
 * ("type", "delete", "walk") joins the step before it, while nothing else happened in between
 * and it doesn't start a `fresh` one. A change that leaves the text as it was, such as a move,
 * ends the step.
 */
function record(line, kind, fresh, change) {
  const before = { text: line.text, cursor: line.cursor };
  const open = line.group;
  const joins = Boolean(kind) && !fresh && open?.kind === kind && open.text === line.text && open.cursor === line.cursor;
  change();
  if (line.text === before.text) {
    line.group = null;
    return;
  }
  if (!joins) {
    line.undos.push(before);
    if (line.undos.length > UNDO_STEPS) line.undos.shift();
  }
  line.redos = [];
  line.group = kind ? { kind, text: line.text, cursor: line.cursor } : null;
}

/**
 * Moves `line` to the last state of `from`, keeping where it was in `to`. A state with the text
 * as it stands is no step, as when Esc ends a walk through the history with the line as typed.
 */
function travel(line, from, to) {
  while (from.length && from.at(-1).text === line.text) from.pop();
  const state = from.pop();
  if (!state) return false;
  to.push({ text: line.text, cursor: line.cursor });
  line.text = state.text;
  line.cursor = state.cursor;
  line.group = null;
  return true;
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
export function editBetween(before, after) {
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
export function previousBoundary(text, index) {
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
export function cellsBetween(text, start, end) {
  let cells = 0;
  for (const { segment } of graphemes.segment(text.slice(start, end))) cells += graphemeWidth(segment);
  return cells;
}

/**
 * The index of the character `column` cells after `start`, before `end`: the one the column falls
 * on, or `end` when the text is shorter.
 */
export function indexAtColumn(text, start, end, column) {
  let cells = 0;
  for (const { index, segment } of graphemes.segment(text.slice(start, end))) {
    const width = graphemeWidth(segment);
    if (cells + width > column) return start + index;
    cells += width;
  }
  return end;
}

/** The start of the character after the one at `index`. */
export function nextBoundary(text, index) {
  for (const { index: start, segment } of graphemes.segment(text)) {
    if (start + segment.length > index) return start + segment.length;
  }
  return text.length;
}

/**
 * What a key press does to the command line:
 *
 * - `{ edit }`: an edit done here (see `CommandLine.edit`);
 * - `{ insert, expand }`: text to insert, as if typed, and whether it may expand the abbreviation
 *   before it (SCL-50);
 * - `{ run: true }`: run the command;
 * - `{ key }`: send a key that leaves the line alone, such as ⌃L clearing the screen;
 * - `{ pass }`: send a key while the line is empty, such as ⌃D ending the shell;
 * - `{ complete }`: complete the word at the cursor (SCL-31), or with the menu open move through
 *   it: 1 for Tab, -1 for ⇧Tab;
 * - `{ step }`: ↑ (-1) or ↓ (1): to the line above or below, else through the history (SCL-41);
 * - `{ search: true }`: search the history (SCL-42);
 * - `{ cancel: true }`: put back the line as typed before stepping through the history;
 * - `{ dir }`: on an empty line, change to the directory before (-1) or after (1) in the tab's
 *   history of them (SCL-66);
 * - `{ sudo: true }`: toggle `sudo` (SCL-62);
 * - `{ editor: true }`: edit the line in the user's editor (SCL-63);
 * - `{ manual: true }`, `{ describe: true }`: the manual page of the command at the cursor, or its
 *   one-line description (SCL-64);
 * - `{ list: true }`: list the directory at the cursor, or the current one (SCL-65);
 * - `{ handOff }`: give the line to the shell's own line editor, then send these bytes;
 * - null: no key for the command line. Typed text arrives through the input element instead, and
 *   ⌘ shortcuts go to the menu.
 *
 * →, ⌃F and End take a suggestion showing at the end of the line, and ⌥→ its next word (SCL-11),
 * whether Option is Meta or not. Space may expand the abbreviation before it; ⇧Space never does
 * (SCL-51). ⌥Space types a plain space, rather than the no-break space macOS gives it (SCL-24), and
 * expands like Space unless ⇧ is down too. ⌃P and ⌃N are ↑ and ↓, as in the shell's own line
 * editor; Esc cancels only while stepping through the history.
 *
 * ⌥←, ⌥→, ⌥⌫ and ⌥↩ type no character, so they work whatever the Option keys are set to (SCL-60,
 * SCL-61). The ⌥ letters (⌥B and ⌥F, which move by word as in the shell; ⌥S, ⌥E, ⌥H, ⌥W, ⌥L) work
 * with an Option key set to Meta (Appendix A), by the letter the key has on the user's layout.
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
  if (key === " " && !ctrl && !alt) return shift ? { insert: " " } : { insert: " ", expand: true };
  if (!ctrl && !alt && !shift) {
    const edit = PLAIN_EDITS[key];
    if (edit) return { edit };
    if (key === "Enter") return { run: true };
    if (key === "ArrowUp") return { step: -1 };
    if (key === "ArrowDown") return { step: 1 };
    if (key === "Escape" && line.walking) return { cancel: true };
  }
  if (key === "Tab" && !ctrl && !alt) return { complete: shift ? -1 : 1 };
  if (key === "F1" && !ctrl && !alt && !shift) return { manual: true };
  if (alt && !ctrl && !shift) {
    if (key === "Enter") return { edit: "newline" };
    if (key === "Backspace") return { edit: "killWordBack" };
    if (key === "ArrowLeft" || key === "ArrowRight") {
      const forward = key === "ArrowRight";
      if (forward && line.suggestion) return { edit: "acceptWord" };
      if (empty) return { dir: forward ? 1 : -1 };
      return { edit: forward ? "wordRight" : "wordLeft" };
    }
    const letter = mode.optionAsMeta ? metaChar(event, mode) : null;
    const action = letter && META_ACTIONS[letter];
    if (action) {
      if (action.edit === "wordRight" && line.suggestion) return { edit: "acceptWord" };
      return action;
    }
  }
  if (alt && !ctrl && event.code === "Space") return shift ? { insert: " " } : { insert: " ", expand: true };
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
const CONTROL_EDITS = {
  a: "home",
  e: "end",
  b: "left",
  f: "right",
  h: "backspace",
  w: "killWordBack",
  u: "killLineStart",
  k: "killLineEnd",
  y: "yank",
};
// Option-as-Meta letters, by the character the key types on the user's layout.
const META_ACTIONS = {
  b: { edit: "wordLeft" },
  f: { edit: "wordRight" },
  s: { sudo: true },
  e: { editor: true },
  h: { manual: true },
  w: { describe: true },
  l: { list: true },
};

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

/**
 * Where a click puts the cursor in `text`, laid out from column `col` of a grid `cols` wide as
 * `layoutCommandLine` lays it (SCL-60): the place between characters nearest cell `[row, column]`
 * of its rows, `right` saying whether the click fell on the cell's right half. A click above the
 * line goes to its start; one below it, or on a row of the suggestion only, to its end.
 */
export function indexAtCell(text, col, cols, row, column, right = false) {
  cols = Math.max(1, cols);
  if (row < 0) return 0;
  const invisible = new Set(invisibleChars(text).map(([index]) => index));
  /** Each place the cursor can be, as `[row, col, index]`, laid out as `layoutCommandLine` does. */
  const places = [];
  let at = Math.min(col, cols);
  let r = 0;
  let filled = 0;
  const newRow = () => {
    r++;
    at = 0;
    filled = 0;
  };
  const place = (width) => {
    if (at + width > cols) newRow();
    at += width;
    filled++;
  };
  const before = (index) => {
    places.push([r, at, index]);
    if (at >= cols) places.push([r + 1, 0, index]);
  };
  for (const { index, segment } of graphemes.segment(text)) {
    before(index);
    const startRow = r;
    let i = index;
    for (const char of segment) {
      if (char === "\n") newRow();
      else if (char === "\t") {
        if (at >= cols) newRow();
        for (let n = TAB_STOP - (at % TAB_STOP); n > 0 && at < cols; n--) place(1);
      } else {
        const width = charWidth(char.codePointAt(0));
        if (width > 0 || (width === 0 && (invisible.has(i) || filled === 0))) place(Math.max(width, 1));
      }
      i += char.length;
    }
    // A character that didn't fit on the row starts the next one.
    if (r > startRow && segment !== "\n") places.push([r, 0, index]);
  }
  before(text.length);

  const x = column + (right ? 1 : 0);
  let best = null;
  for (const [placeRow, placeCol, index] of places) {
    if (placeRow !== row) continue;
    const distance = Math.abs(placeCol - x);
    if (best === null || distance < best.distance) best = { distance, index };
  }
  return best?.index ?? text.length;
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
