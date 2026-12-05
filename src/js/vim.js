// Vim mode on the command line (§4.7.1): modal editing of the smart command line with Vim's keys,
// turned on by the Command-line editing setting (VIM-01). It edits the same `CommandLine` the
// standard keys do, so suggestions, highlighting, completion, history and undo keep working.
//
// Normal, Insert, Visual (characterwise and linewise) and Replace modes (VIM-02); each prompt
// starts in the mode the settings choose. The keys of Appendix B work as in Vim (VIM-03): counts,
// the operators `d`, `c` and `y` with a motion or a text object, and `.` to repeat the last change.
// The cursor shows the mode: a block in Normal and Visual mode, a bar in Insert mode and an
// underline in Replace mode (VIM-04). Esc is a key of its own in the browser, never the start of
// an ⌥ sequence, so it changes mode at once (VIM-05).
//
// In Normal mode `j` and `k` move between the lines of a command, and from its first or last line
// through the history, as ↑ and ↓ do (VIM-06). `/` and `?` open history search, where ⌃R would in
// Insert mode, and ⌃R redoes (SCL-42). In Insert mode the standard keys work, completion and
// suggestions included; in Normal mode `l` or `$` on the last character takes the suggestion, and
// `w` its next word (VIM-08). A two-key escape such as `jk` may go to Normal mode (VIM-09).
//
// Typed characters arrive as text, through the input element, so keyboard layouts and dead keys
// work in every mode; Normal mode reads them as keys. What the engine can't do on the line itself
// it hands back as effects for main.js: stepping through or searching the history, running the
// command, and yanking or putting text, which go to the system clipboard or a register (VIM-07).
//
// This module is plain data and pure functions, tested without a window.

import { cellsBetween, cleanText, editBetween, indexAtColumn, nextBoundary, previousBoundary } from "./command-line.js";

const graphemes = new Intl.Segmenter(undefined, { granularity: "grapheme" });

/** The cursor shape for each mode, as the Terminal Core numbers them: block, underline, beam. */
const SHAPES = { normal: 0, visual: 0, visualLine: 0, insert: 2, replace: 1 };
/** The largest count a command takes, so a typo can't make it loop for long. */
export const MAX_COUNT = 999;

/**
 * What happens on the line, for main.js to carry out:
 *
 * - `{ step }`: ↑ (-1) or ↓ (1): the line above or below, else through the history (VIM-06);
 * - `{ history }`: the next older (-1) or newer (1) command found, as `n` and `N` go;
 * - `{ search: true }`: open history search (SCL-42);
 * - `{ cancel: true }`: put back the line as typed before stepping through the history;
 * - `{ run: true }`: run the command;
 * - `{ write: {text, linewise} }`: keep yanked or deleted text (VIM-07);
 * - `{ put: {before, count} }`: fetch the kept text and give it to `put`;
 * - `{ type }`: text typed after a key that had effects, to act on after them, in order.
 *
 * @typedef {object} Effect
 */

export class Vim {
  /**
   * @param {{escapeKeys?: string}} options `escapeKeys`: two keys that go from Insert mode to
   *   Normal mode, typed one after the other (VIM-09), or "".
   */
  constructor({ escapeKeys = "" } = {}) {
    /** "insert", "normal", "visual", "visualLine" or "replace". */
    this.mode = "insert";
    this.setEscapeKeys(escapeKeys);
    /** Keys of a command not finished yet, such as `2d` or `f`. */
    this.pending = [];
    /** Whether the command waits for a character, as `f`, `t` and `r` do. */
    this.awaitingChar = false;
    /** Where Visual mode's selection started. */
    this.anchor = 0;
    /** The last `f`, `F`, `t` or `T`, for `;` and `,`. */
    this.lastFind = null;
    /** The last change, for `.`: the command, and the text an insert it began left. */
    this.lastChange = null;
    /** The insert in progress: where undo stood, the command that began it, the text then. */
    this.session = null;
    /** What Replace mode typed over, for Backspace to put back. */
    this.replaced = [];
    /** Whether the last key typed in Insert mode was the first escape key. */
    this.primed = false;
    /** Whether history search opened from Normal mode, which it goes back to after. */
    this.searching = false;
  }

  /** Sets the two-key escape (VIM-09): two characters that aren't blanks, else none. */
  setEscapeKeys(keys) {
    const chars = splitChars(keys ?? "");
    const valid = chars.length === 2 && chars.every((char) => !/[\s\p{Cc}]/u.test(char));
    this.escapeKeys = valid ? chars : null;
  }

  get visual() {
    return this.mode === "visual" || this.mode === "visualLine";
  }

  /** The cursor's shape for the mode, by the Terminal Core's numbers (VIM-04). */
  get shape() {
    return SHAPES[this.mode] ?? 0;
  }

  /** The mode the indicator shows (UI-05). */
  get indicator() {
    return this.visual ? "visual" : this.mode;
  }

  /** Starts a new prompt's `line` in `startMode`, "insert" or "normal" (VIM-02). */
  reset(line, startMode = "insert") {
    this.mode = startMode === "normal" ? "normal" : "insert";
    this.pending = [];
    this.awaitingChar = false;
    this.primed = false;
    this.searching = false;
    this.replaced = [];
    this.session = this.mode === "insert" ? newSession(line, null) : null;
    this.settle(line);
  }

  /**
   * Brings the line in line with the mode: in Normal and Visual mode the cursor rests on a
   * character, and Visual mode's selection shows.
   */
  settle(line) {
    const resting = this.mode === "normal" || this.visual;
    line.onChar = resting;
    if (resting) line.cursor = line.restingCursor();
    const selection = this.visual ? this.selection(line) : null;
    line.select(selection ? [selection.start, selection.end] : null);
  }

  /**
   * Who takes a key press: "vim" for `keydown`; "text" for none, so it arrives as text, which
   * `type` takes; null for the standard keys (`keyAction`). In Insert mode a key that types
   * nothing ends a two-key escape.
   *
   * @param {{key: string, code: string, ctrlKey: boolean, altKey: boolean, metaKey: boolean}} event
   * @param {{optionAsMeta?: boolean}} context
   */
  takes(event, { optionAsMeta = false } = {}) {
    const { key, ctrlKey: ctrl, altKey: alt, metaKey: cmd } = event;
    if (cmd) return null;
    const typed = splitChars(key).length === 1 && !ctrl && !(alt && optionAsMeta);
    const escape = isEscape(event);
    if (this.mode === "insert") {
      if (!typed && !MODIFIER_KEYS.has(key)) this.primed = false;
      return escape ? "vim" : null;
    }
    if (this.mode === "replace") {
      if (escape || (key === "Backspace" && !ctrl && !alt)) return "vim";
      return typed ? "text" : null;
    }
    if (typed) return "text";
    if (escape) return "vim";
    if (ctrl && !alt) return ["r", "v"].includes(controlLetter(event)) ? "vim" : null;
    if (!ctrl && !alt && (key in SPECIAL_KEYS || key === "Enter")) return "vim";
    return null;
  }

  /**
   * A key press `takes` gave to Vim: Esc, Replace mode's Backspace, and in Normal and Visual mode
   * ↩, ⌃R, and the keys that move as `h`, `j`, `k`, `l`, `0` and `$` do, and delete as `x`.
   *
   * @returns {Effect[]}
   */
  keydown(event, line, context = {}) {
    let effects = [];
    if (isEscape(event)) effects = this.escape(line, context);
    else if (this.mode === "replace") this.replaceBack(line);
    else if (event.ctrlKey) {
      const count = pendingCount(this.pending);
      this.clearPending();
      // ⌃V selects a block in copy mode only (VIM-12); here it does nothing.
      if (controlLetter(event) === "r" && !this.visual) effects = this.execute({ name: "redo", count }, line, context);
    } else if (event.key === "Enter") {
      this.clearPending();
      if (this.visual) this.mode = "normal";
      effects = [{ run: true }];
    } else if (this.awaitingChar) {
      this.clearPending();
    } else {
      effects = this.feed(SPECIAL_KEYS[event.key], line, context);
    }
    this.settle(line);
    return effects;
  }

  /**
   * Text typed into the line: inserted in Insert mode, typed over in Replace mode, and read as
   * keys in Normal and Visual mode. What follows a key with effects comes back as a `type` effect,
   * to act on after them.
   *
   * @returns {Effect[]}
   */
  type(text, line, context = {}) {
    const chars = splitChars(text);
    for (let i = 0; i < chars.length; i++) {
      let effects = [];
      if (this.mode === "insert") effects = this.typeInsert(chars[i], line);
      else if (this.mode === "replace") this.overwrite(line, chars[i]);
      else effects = this.feed(chars[i], line, context);
      if (effects.length) {
        const rest = chars.slice(i + 1).join("");
        if (rest) effects.push({ type: rest });
        this.settle(line);
        return effects;
      }
    }
    this.settle(line);
    return [];
  }

  /**
   * Puts `register`, `{text, linewise}` or null for nothing kept, as the `put` effect asked:
   * after the cursor, or `before` it, `count` times. Lines go below or above the cursor's line. In
   * Visual mode it takes the selection's place, and the selection is kept instead.
   *
   * @returns {Effect[]}
   */
  put(line, register, { before = false, count = 1 } = {}) {
    const effects = [];
    const text = register?.text ? cleanText(register.text) : "";
    const linewise = Boolean(register?.linewise);
    const body = linewise && text.endsWith("\n") ? text.slice(0, -1) : text;
    const times = Math.max(1, Math.min(count || 1, MAX_COUNT));
    if (this.visual) {
      const selection = this.selection(line);
      this.mode = "normal";
      if (text) {
        const mark = line.checkpoint();
        const old = line.text.slice(selection.start, selection.end);
        const put = linewise
          ? Array(times).fill(body).join("\n")
          : body.repeat(times);
        const replacement = linewise && !selection.linewise ? `\n${put}\n` : put;
        line.replace(selection.start, selection.end, replacement);
        line.moveTo(lastOf(line.text, selection.start, selection.start + replacement.length));
        line.squash(mark);
        keep(effects, selection.linewise ? `${old}\n` : old, Boolean(selection.linewise));
      }
      this.settle(line);
      return effects;
    }
    if (!text) return effects;
    const { text: current, cursor } = line;
    const mark = line.checkpoint();
    if (linewise) {
      const lines = Array(times).fill(body).join("\n");
      if (before) {
        const at = lineStart(current, cursor);
        line.replace(at, at, `${lines}\n`);
        line.moveTo(firstNonBlank(line.text, at));
      } else {
        const at = lineEnd(current, cursor);
        line.replace(at, at, `\n${lines}`);
        line.moveTo(firstNonBlank(line.text, at + 1));
      }
    } else {
      const put = body.repeat(times);
      const onEmptyLine = lineStart(current, cursor) === lineEnd(current, cursor);
      const at = before || onEmptyLine ? cursor : nextBoundary(current, cursor);
      line.replace(at, at, put);
      line.moveTo(lastOf(line.text, at, at + put.length));
    }
    line.squash(mark);
    this.settle(line);
    return effects;
  }

  /** History search closed: back to Normal mode if it opened from there. Whether it did. */
  leaveSearch(line) {
    if (!this.searching) return false;
    this.searching = false;
    if (this.mode === "insert") this.mode = "normal";
    this.settle(line);
    return true;
  }

  /**
   * ↩ found the command unfinished (SCL-61): it goes on on a new line, typed in Insert mode, so
   * from Normal mode the cursor first goes to the end.
   */
  continueLine(line) {
    if (this.mode === "insert") return;
    this.clearPending();
    this.mode = "insert";
    line.moveTo(line.text.length);
    this.session = newSession(line, null);
    this.settle(line);
  }

  // Keys

  clearPending() {
    this.pending = [];
    this.awaitingChar = false;
  }

  /** Esc: Insert or Replace mode to Normal, stepping back onto a character as Vim does. */
  escape(line, context = {}) {
    this.primed = false;
    if (this.mode === "insert" || this.mode === "replace") {
      this.finishSession(line);
      this.mode = "normal";
      if (line.cursor > lineStart(line.text, line.cursor)) line.moveTo(previousBoundary(line.text, line.cursor));
    } else if (this.pending.length) {
      this.clearPending();
    } else if (this.visual) {
      this.mode = "normal";
    } else if (context.walking) {
      return [{ cancel: true }];
    }
    this.settle(line);
    return [];
  }

  /** One key of Normal or Visual mode: a command is carried out once its keys are complete. */
  feed(key, line, context) {
    this.pending.push(key);
    const parsed = parse(this.pending, this.visual);
    if (parsed.more) {
      this.awaitingChar = parsed.char;
      return [];
    }
    this.clearPending();
    return parsed.command ? this.execute(parsed.command, line, context) : [];
  }

  /** Text typed in Insert mode, unless it completes the two-key escape (VIM-09). */
  typeInsert(char, line) {
    const keys = this.escapeKeys;
    if (keys && this.primed && char === keys[1] && line.before.endsWith(keys[0])) {
      this.primed = false;
      line.edit("backspace");
      return this.escape(line);
    }
    this.primed = Boolean(keys) && char === keys[0];
    line.insert(char);
    return [];
  }

  /** Replace mode: `char` takes the place of the character at the cursor, or goes at the end. */
  overwrite(line, char) {
    const { text, cursor } = line;
    if (char === "\n" || cursor >= lineEnd(text, cursor)) {
      this.replaced.push("");
      line.replace(cursor, cursor, char, "type");
      return;
    }
    const next = nextBoundary(text, cursor);
    this.replaced.push(text.slice(cursor, next));
    line.replace(cursor, next, char, "type");
  }

  /** Replace mode's Backspace: back a character, putting back what was typed over. */
  replaceBack(line) {
    const { text, cursor } = line;
    if (cursor <= lineStart(text, cursor)) return;
    const previous = previousBoundary(text, cursor);
    if (this.replaced.length) line.replace(previous, cursor, this.replaced.pop(), "type");
    line.moveTo(previous);
  }

  // Commands

  /** Carries out a parsed command. */
  execute(command, line, context = {}) {
    if (this.visual) return this.executeVisual(command, line, context);
    if (command.op) {
      return this.change(command.op === "y" ? null : command, line, (mark) => this.operate(command, line, mark));
    }
    if (command.motion) return this.move(command, line, context);
    const { text, cursor } = line;
    const count = command.count || 1;
    switch (command.name) {
      case "i":
      case "a":
      case "I":
      case "A":
      case "o":
      case "O":
        return this.change(command, line, (mark) => this.insertCommand(command, line, mark));
      case "R":
        return this.change(command, line, (mark) => this.beginInsert(line, mark, command, { mode: "replace" }));
      case "x":
      case "X":
      case "s":
      case "D":
      case "C": {
        const op = command.name === "x" || command.name === "X" || command.name === "D" ? "d" : "c";
        const start = lineStart(text, cursor);
        const end = lineEnd(text, cursor);
        let range;
        if (command.name === "X") range = { start: stepBack(text, cursor, count, start), end: cursor };
        else if (command.name === "x" || command.name === "s") {
          range = { start: cursor, end: stepOn(text, cursor, count, end) };
        }
        else range = { start: cursor, end: lineEnd(text, lineBoundsAt(text, cursor, count - 1)) };
        return this.change(command, line, (mark) => this.apply(op, range, line, mark, command));
      }
      case "S":
      case "Y": {
        const op = command.name === "S" ? "c" : "y";
        const lines = { op, lines: true, count: command.count };
        return this.change(op === "y" ? null : command, line, (mark) => this.operate(lines, line, mark, command));
      }
      case "r": {
        const end = lineEnd(text, cursor);
        const chars = splitChars(text.slice(cursor, end));
        if (chars.length < count) return [];
        const over = chars.slice(0, count).join("").length;
        return this.change(command, line, () => {
          line.replace(cursor, cursor + over, command.char.repeat(count));
          line.moveTo(cursor + command.char.length * (count - 1));
        });
      }
      case "~": {
        const end = stepOn(text, cursor, count, lineEnd(text, cursor));
        if (end === cursor) return [];
        return this.change(command, line, () => {
          line.replace(cursor, end, toggleCase(text.slice(cursor, end)));
        });
      }
      case "p":
      case "P":
        this.lastChange = { command, text: null };
        return [{ put: { before: command.name === "P", count } }];
      case "u":
        for (let n = 0; n < count; n++) if (!line.undo()) break;
        return [];
      case "redo":
        for (let n = 0; n < count; n++) if (!line.redo()) break;
        return [];
      case ".":
        return this.repeat(line, command.count, context);
      case "v":
      case "V":
        this.mode = command.name === "v" ? "visual" : "visualLine";
        this.anchor = cursor;
        return [];
      case "n":
      case "N":
        return [{ history: command.name === "n" ? -1 : 1 }];
      case "/":
      case "?":
        this.mode = "insert";
        this.searching = true;
        return [{ search: true }];
      case "vop":
        return this.repeatVisual(command, line, context);
    }
    return [];
  }

  /**
   * A motion in Normal mode. On the last character, `l` and `$` take the suggestion and `w` its
   * next word (VIM-08). `j` and `k` past the command's first or last line, or while stepping
   * through the history, go on through it (VIM-06).
   */
  move(command, line, context) {
    const { key } = command.motion;
    const { text, cursor } = line;
    if (line.suggestion && nextBoundary(text, cursor) === text.length) {
      if (key === "l" || key === " " || key === "$") {
        line.edit("right");
        return [];
      }
      if (key === "w") {
        line.edit("acceptWord");
        return [];
      }
    }
    if (key === "j" || key === "k") {
      const step = key === "k" ? -1 : 1;
      const row = lineOf(text, cursor);
      if (context.walking || (step < 0 ? row === 0 : row === lineCount(text) - 1)) return [{ step }];
    }
    const target = this.motion(text, cursor, command.motion, command.count, false);
    if (target) line.moveTo(target.to);
    return [];
  }

  /**
   * Where `motion` goes from `from`, `count` times: `{to, inclusive, linewise}`, or null if it
   * can't. With an operator (`withOp`), `l` may go just past the line's last character.
   */
  motion(text, from, { key, char }, count, withOp) {
    const n = Math.max(1, count || 0);
    const start = lineStart(text, from);
    const end = lineEnd(text, from);
    switch (key) {
      case "h":
        return { to: stepBack(text, from, n, start) };
      case "l":
      case " ": {
        const limit = withOp ? end : lastChar(text, from);
        return { to: Math.min(stepOn(text, from, n, end), Math.max(limit, from)) };
      }
      case "j":
      case "k": {
        const row = lineOf(text, from);
        const target = Math.max(0, Math.min(lineCount(text) - 1, row + (key === "j" ? n : -n)));
        if (target === row) return null;
        const [targetStart, targetEnd] = lineBounds(text, target);
        const column = cellsBetween(text, start, from);
        return { to: indexAtColumn(text, targetStart, targetEnd, column), linewise: true };
      }
      case "w":
      case "W": {
        let to = from;
        for (let i = 0; i < n; i++) to = wordForward(text, to, key === "W");
        return { to };
      }
      case "b":
      case "B": {
        let to = from;
        for (let i = 0; i < n; i++) to = wordBack(text, to, key === "B");
        return { to };
      }
      case "e":
      case "E": {
        let to = from;
        for (let i = 0; i < n; i++) to = wordEndForward(text, to, key === "E");
        return { to, inclusive: true };
      }
      case "0":
      case "<Home>":
        return { to: start };
      case "^":
        return { to: firstNonBlank(text, from) };
      case "$": {
        const row = lineOf(text, from) + n - 1;
        if (row >= lineCount(text)) return null;
        const [rowStart, rowEnd] = lineBounds(text, row);
        return { to: lastChar(text, rowStart), inclusive: rowEnd > rowStart };
      }
      case "%": {
        const to = matchBracket(text, from);
        return to === null ? null : { to, inclusive: true };
      }
      case "G":
      case "gg": {
        const last = lineCount(text) - 1;
        const row = count ? Math.min(count - 1, last) : key === "G" ? last : 0;
        return { to: firstNonBlank(text, lineBounds(text, row)[0]), linewise: true };
      }
      case "f":
      case "F":
      case "t":
      case "T":
        this.lastFind = { kind: key, char };
        return findChar(text, from, key, char, n, false);
      case ";":
      case ",": {
        if (!this.lastFind) return null;
        const { kind, char: found } = this.lastFind;
        const reversed = { f: "F", F: "f", t: "T", T: "t" }[kind];
        return findChar(text, from, key === ";" ? kind : reversed, found, n, true);
      }
    }
    return null;
  }

  /** An operator with a motion, a text object, or doubled for whole lines (`dd`, `cc`, `yy`). */
  operate(command, line, mark, record = command) {
    const { text, cursor } = line;
    let range;
    if (command.lines) {
      const row = lineOf(text, cursor);
      range = linesRange(text, row, Math.min(lineCount(text) - 1, row + Math.max(1, command.count || 0) - 1));
    } else if (command.object) {
      const found = textObject(text, cursor, command.object, Math.max(1, command.count || 0));
      if (!found) return [];
      range = { start: found[0], end: found[1] };
    } else {
      const { key } = command.motion;
      const big = key === "W";
      let target;
      // `cw` on a word changes to its end, as `ce` does, but no further (Vim's special case).
      if (command.op === "c" && (key === "w" || big) && !isBlank(text, cursor)) {
        target = { to: changeWordEnd(text, cursor, big, Math.max(1, command.count || 0)), inclusive: true };
      } else {
        target = this.motion(text, cursor, command.motion, command.count, true);
      }
      if (!target) return [];
      if (target.linewise) {
        range = linesRange(text, lineOf(text, Math.min(cursor, target.to)), lineOf(text, Math.max(cursor, target.to)));
        range.to = target.to;
      } else {
        const start = Math.min(cursor, target.to);
        let end = Math.max(cursor, target.to);
        if (target.inclusive && end < text.length) end = nextBoundary(text, end);
        // `dw` over the last word of a line stops at the line's end, not the next line's word.
        if ((key === "w" || big) && text.slice(start, end).includes("\n")) {
          const lineBreak = text.lastIndexOf("\n", end - 1);
          if (/^[ \t]*$/.test(text.slice(lineBreak + 1, end))) end = lineBreak;
        }
        range = { start, end };
      }
    }
    return this.apply(command.op, range, line, mark, record);
  }

  /**
   * Deletes, changes or yanks `range`: `{start, end}` of the text, or `{linewise, a, b}` for its
   * lines `a` to `b`. What it takes is kept (VIM-07).
   */
  apply(op, range, line, mark, command) {
    const effects = [];
    const { text, cursor } = line;
    if (range.linewise) {
      const { a, start, end } = range;
      keep(effects, `${text.slice(start, end)}\n`, true);
      if (op === "y") {
        if (range.to !== undefined && range.to < cursor) line.moveTo(range.to);
      } else if (op === "c") {
        line.replace(start, end, "");
        this.beginInsert(line, mark, command);
      } else {
        let from = start;
        let to = end;
        if (to < text.length) to += 1;
        else if (from > 0) from -= 1;
        line.replace(from, to, "");
        const row = Math.min(a, lineCount(line.text) - 1);
        line.moveTo(firstNonBlank(line.text, lineBounds(line.text, row)[0]));
      }
      return effects;
    }
    const { start, end } = range;
    keep(effects, text.slice(start, end), false);
    if (op === "y") {
      line.moveTo(start);
      return effects;
    }
    if (end > start) line.replace(start, end, "");
    else line.moveTo(start);
    if (op === "c") this.beginInsert(line, mark, command);
    return effects;
  }

  /** `i`, `a`, `I`, `A`, `o` and `O`: Insert mode at their place. */
  insertCommand(command, line, mark) {
    const { text, cursor } = line;
    const start = lineStart(text, cursor);
    const end = lineEnd(text, cursor);
    switch (command.name) {
      case "i":
        return this.beginInsert(line, mark, command);
      case "a":
        return this.beginInsert(line, mark, command, { at: cursor < end ? nextBoundary(text, cursor) : cursor });
      case "I":
        return this.beginInsert(line, mark, command, { at: firstNonBlank(text, cursor, true) });
      case "A":
        return this.beginInsert(line, mark, command, { at: end });
      case "o":
        line.replace(end, end, "\n");
        return this.beginInsert(line, mark, command);
      case "O":
        line.replace(start, start, "\n");
        return this.beginInsert(line, mark, command, { at: start });
    }
    return [];
  }

  /** Starts an insert in `mode`, at `at`, which Esc ends as one change, `command`'s. */
  beginInsert(line, mark, command, { at, mode = "insert" } = {}) {
    if (at !== undefined) line.moveTo(at);
    this.mode = mode;
    this.session = { ...newSession(line, command), mark };
    this.replaced = [];
    return [];
  }

  /**
   * Ends the insert in progress: a count repeats what it typed (`3ihi`), undo takes it back as
   * one step, and `.` can repeat it.
   */
  finishSession(line) {
    const session = this.session;
    this.session = null;
    this.replaced = [];
    if (!session) return;
    const edit = editBetween(session.text, line.text);
    const typed = line.text.slice(edit.start, edit.newEnd);
    if (session.count > 1 && typed && session.repeats) line.insert(typed.repeat(session.count - 1));
    line.squash(session.mark);
    if (session.command) this.lastChange = { command: session.command, text: typed };
  }

  /**
   * Makes what `run` does to the line one change: one step for undo, and the one `.` repeats,
   * unless `command` is null. One that goes on in Insert or Replace mode ends with it.
   */
  change(command, line, run) {
    const mark = line.checkpoint();
    const effects = run(mark) ?? [];
    if (this.mode !== "insert" && this.mode !== "replace") {
      line.squash(mark);
      if (command) this.lastChange = { command, text: null };
    }
    return effects;
  }

  /** `.`: the last change again, with `count` in place of its own if given. */
  repeat(line, count, context) {
    const last = this.lastChange;
    if (!last) return [];
    const command = count ? { ...last.command, count } : last.command;
    const effects = this.execute(command, line, context);
    if (this.mode === "insert") {
      if (last.text) line.insert(last.text);
      this.escape(line);
    } else if (this.mode === "replace") {
      for (const char of splitChars(last.text ?? "")) this.overwrite(line, char);
      this.escape(line);
    }
    return effects;
  }

  // Visual mode

  /** The selection: `{start, end}` of the text, with `linewise`, `a` and `b` for whole lines. */
  selection(line) {
    const { text, cursor } = line;
    const anchor = Math.min(this.anchor, text.length);
    const low = Math.min(anchor, cursor);
    const high = Math.max(anchor, cursor);
    if (this.mode === "visualLine") return linesRange(text, lineOf(text, low), lineOf(text, high));
    return { start: low, end: high < text.length ? nextBoundary(text, high) : high };
  }

  executeVisual(command, line, context) {
    const { text, cursor } = line;
    if (command.motion) {
      const target = this.motion(text, cursor, command.motion, command.count, false);
      if (target) line.moveTo(target.to);
      return [];
    }
    if (command.object) {
      const found = textObject(text, cursor, command.object, Math.max(1, command.count || 0));
      if (found && found[1] > found[0]) {
        this.anchor = found[0];
        line.moveTo(previousBoundary(text, found[1]));
      }
      return [];
    }
    const selection = this.selection(line);
    const { name } = command;
    switch (name) {
      case "v":
      case "V": {
        const mode = name === "v" ? "visual" : "visualLine";
        this.mode = this.mode === mode ? "normal" : mode;
        return [];
      }
      case "o": {
        const anchor = this.anchor;
        this.anchor = cursor;
        line.moveTo(anchor);
        return [];
      }
      case "p":
      case "P":
        return [{ put: { before: name === "P", count: command.count || 1 } }];
    }
    const lines = ["X", "D", "Y", "S", "C", "R"].includes(name);
    const range = lines && !selection.linewise ? this.linesOf(line, selection) : selection;
    const op = { d: "d", x: "d", X: "d", D: "d", c: "c", s: "c", S: "c", C: "c", R: "c", y: "y", Y: "y" }[name];
    const record = {
      name: "vop",
      action: name,
      char: command.char,
      linewise: Boolean(range.linewise),
      size: range.linewise ? range.b - range.a + 1 : splitChars(text.slice(range.start, range.end)).length,
    };
    this.mode = "normal";
    if (op) {
      if (op === "y") line.moveTo(range.start);
      return this.change(op === "y" ? null : record, line, (mark) => this.apply(op, range, line, mark, record));
    }
    const change = (convert) =>
      this.change(record, line, () => {
        line.replace(range.start, range.end, convert(text.slice(range.start, range.end)));
        line.moveTo(range.start);
      });
    switch (name) {
      case "~":
        return change(toggleCase);
      case "u":
        return change((part) => part.toLowerCase());
      case "U":
        return change((part) => part.toUpperCase());
      case "r":
        return change((part) => splitChars(part).map((char) => (char === "\n" ? char : command.char)).join(""));
    }
    return [];
  }

  /** The whole lines a characterwise selection touches. */
  linesOf(line, selection) {
    const { text } = line;
    return linesRange(text, lineOf(text, selection.start), lineOf(text, Math.max(selection.start, selection.end - 1)));
  }

  /** `.` after a Visual mode change: the same change over as many characters or lines. */
  repeatVisual(command, line, context) {
    const { text, cursor } = line;
    this.anchor = cursor;
    this.mode = command.linewise ? "visualLine" : "visual";
    if (command.linewise) {
      const row = Math.min(lineCount(text) - 1, lineOf(text, cursor) + command.size - 1);
      line.moveTo(lineBounds(text, row)[0]);
    } else {
      line.moveTo(stepOn(text, cursor, Math.max(0, command.size - 1), text.length));
    }
    return this.executeVisual({ name: command.action, char: command.char }, line, context);
  }
}

// Parsing: `[count] command`, where an operator takes `[count] motion`, a text object, or itself.

/** Motions, by their keys; `f`, `F`, `t` and `T` take a character, and `g` goes with `g`. */
const MOTIONS = new Set([..."hl jkwbeWBE0^$%G;,", "<Home>"]);
const FINDS = new Set("fFtT");
const OPERATORS = new Set("dcy");
const COMMANDS = new Set("xXsSCDYpPoOiaIAu.vVR~nN/?");
const VISUAL_COMMANDS = new Set("dxXDcsSCRyY~uUpPovV");
const OBJECTS = new Set("wW\"'`()b[]{}B<>");

/** Keys that aren't characters, as the Normal mode keys they act as. */
const SPECIAL_KEYS = {
  Backspace: "h",
  ArrowLeft: "h",
  ArrowRight: "l",
  ArrowUp: "k",
  ArrowDown: "j",
  Home: "<Home>",
  End: "$",
  Delete: "x",
};
const MODIFIER_KEYS = new Set(["Shift", "Control", "Alt", "Meta", "CapsLock", "Fn"]);

/**
 * Reads the keys of a command: `{command}` once complete (null if they make none), or
 * `{more, char}` while more are to come, `char` when the next is a character to find or put.
 */
export function parse(keys, visual = false) {
  let i = 0;
  const more = (char = false) => ({ more: true, char });
  const count = () => {
    let digits = "";
    while (i < keys.length && /^\d$/.test(keys[i]) && (digits || keys[i] !== "0")) digits += keys[i++];
    return digits ? Math.min(Number(digits), MAX_COUNT) : 0;
  };
  /** A motion from key `k`: `{key, char}`, "more" or "char" while incomplete, or null. */
  const motion = (k) => {
    if (MOTIONS.has(k)) return { key: k };
    if (FINDS.has(k)) return i < keys.length ? { key: k, char: keys[i++] } : "char";
    if (k === "g") return i < keys.length ? (keys[i++] === "g" ? { key: "gg" } : null) : "more";
    return null;
  };
  /** A text object from key `k`: `{kind, inner}`, "more", null, or undefined for none. */
  const object = (k) => {
    if (k !== "i" && k !== "a") return undefined;
    if (i >= keys.length) return "more";
    const kind = keys[i++];
    return OBJECTS.has(kind) ? { kind, inner: k === "i" } : null;
  };
  const finish = (found, wrap) => {
    if (found === "char") return more(true);
    if (found === "more") return more();
    return { command: found ? wrap(found) : null };
  };

  const first = count();
  if (i >= keys.length) return more();
  const k = keys[i++];
  if (visual) {
    const found = object(k);
    if (found !== undefined) return finish(found, (o) => ({ object: o, count: first }));
    if (k === "r") return i < keys.length ? { command: { name: "r", char: keys[i++], count: first } } : more(true);
    if (VISUAL_COMMANDS.has(k)) return { command: { name: k, count: first } };
  } else if (OPERATORS.has(k)) {
    const second = count();
    if (i >= keys.length) return more();
    const total = first || second ? Math.min((first || 1) * (second || 1), MAX_COUNT) : 0;
    const m = keys[i++];
    if (m === k) return { command: { op: k, lines: true, count: total } };
    const found = object(m);
    if (found !== undefined) return finish(found, (o) => ({ op: k, object: o, count: total }));
    return finish(motion(m), (mo) => ({ op: k, motion: mo, count: total }));
  } else {
    if (k === "r") return i < keys.length ? { command: { name: "r", char: keys[i++], count: first } } : more(true);
    if (COMMANDS.has(k)) return { command: { name: k, count: first } };
  }
  return finish(motion(k), (mo) => ({ motion: mo, count: first }));
}

// The text: lines, words, characters to find, brackets and quotes.

export function splitChars(text) {
  return Array.from(graphemes.segment(text), ({ segment }) => segment);
}

export function isEscape(event) {
  return (event.key === "Escape" && !event.altKey) || (event.ctrlKey && !event.altKey && event.code === "BracketLeft");
}

export function controlLetter(event) {
  return (/^Key([A-Z])$/.exec(event.code)?.[1] ?? event.key).toLowerCase();
}

/** The count typed before a key that isn't a character, such as ⌃R. */
function pendingCount(keys) {
  const digits = keys.join("");
  return /^[1-9]\d*$/.test(digits) ? Math.min(Number(digits), MAX_COUNT) : 0;
}

function newSession(line, command) {
  return {
    mark: line.checkpoint(),
    command,
    text: line.text,
    count: Math.max(1, command?.count || 0),
    repeats: ["i", "a", "I", "A"].includes(command?.name),
  };
}

/** Keeps `text` for put, as yanked or deleted (VIM-07). */
function keep(effects, text, linewise) {
  if (text) effects.push({ write: { text, linewise } });
}

/** Where the line holding `index` starts. */
export function lineStart(text, index) {
  return index <= 0 ? 0 : text.lastIndexOf("\n", index - 1) + 1;
}

/** Where the line holding `index` ends: its line break, or the end of the text. */
export function lineEnd(text, index) {
  const end = text.indexOf("\n", index);
  return end < 0 ? text.length : end;
}

/** Which line holds `index`, from 0. */
function lineOf(text, index) {
  let row = 0;
  for (let at = text.indexOf("\n"); at >= 0 && at < index; at = text.indexOf("\n", at + 1)) row++;
  return row;
}

function lineCount(text) {
  return text.split("\n").length;
}

/** Where line `row` starts and ends. */
function lineBounds(text, row) {
  let start = 0;
  for (let i = 0; i < row; i++) {
    const next = text.indexOf("\n", start);
    if (next < 0) break;
    start = next + 1;
  }
  return [start, lineEnd(text, start)];
}

/** The start of the line `rows` below the one holding `index`, or of the last line. */
function lineBoundsAt(text, index, rows) {
  const row = Math.min(lineCount(text) - 1, lineOf(text, index) + rows);
  return row === lineOf(text, index) ? index : lineBounds(text, row)[0];
}

/** Lines `a` to `b`, as an operator's range. */
function linesRange(text, a, b) {
  return { linewise: true, a, b, start: lineBounds(text, a)[0], end: lineBounds(text, b)[1] };
}

/** The last character of the line holding `index`, or its start when it is empty. */
function lastChar(text, index) {
  const start = lineStart(text, index);
  const end = lineEnd(text, index);
  return end > start ? previousBoundary(text, end) : start;
}

/** The last character from `start` to `end`, or `start` when there is none. */
function lastOf(text, start, end) {
  return end > start ? previousBoundary(text, end) : start;
}

/**
 * The first character of the line holding `index` that isn't a blank, or its last character
 * when all are; `orEnd` gives the line's end then instead, as `I` wants.
 */
function firstNonBlank(text, index, orEnd = false) {
  const end = lineEnd(text, index);
  let at = lineStart(text, index);
  while (at < end && (text[at] === " " || text[at] === "\t")) at++;
  return at < end || orEnd ? at : lastChar(text, index);
}

/** `count` characters on from `index`, but not past `limit`. */
function stepOn(text, index, count, limit) {
  let at = index;
  for (let i = 0; i < count && at < limit; i++) at = Math.min(nextBoundary(text, at), limit);
  return at;
}

/** `count` characters back from `index`, but not before `limit`. */
function stepBack(text, index, count, limit) {
  let at = index;
  for (let i = 0; i < count && at > limit; i++) at = Math.max(previousBoundary(text, at), limit);
  return at;
}

function isBlank(text, index) {
  return text[index] === " " || text[index] === "\t";
}

const BLANK = 0;
const PUNCTUATION = 1;
const KEYWORD = 2;
const LINE_BREAK = 3;

/** A character's class for word motions: a WORD (`big`) is anything but blanks. */
function classOf(char, big) {
  if (char === "\n") return LINE_BREAK;
  if (/^\s/u.test(char)) return BLANK;
  if (big) return KEYWORD;
  return /^[\p{L}\p{N}\p{M}_]/u.test(char) ? KEYWORD : PUNCTUATION;
}

/** The text's characters as the user sees them, with where each starts and the end after them. */
function charsOf(text) {
  const chars = [];
  const at = [];
  for (const { index, segment } of graphemes.segment(text)) {
    chars.push(segment);
    at.push(index);
  }
  at.push(text.length);
  return { chars, at };
}

/** The position, among `chars`, of the character holding `index`. */
function positionOf({ at }, index) {
  let low = 0;
  let high = at.length - 1;
  while (low < high) {
    const middle = (low + high + 1) >> 1;
    if (at[middle] <= index) low = middle;
    else high = middle - 1;
  }
  return low;
}

/** `w`: the start of the next word, an empty line counting as one. */
function wordForward(text, index, big) {
  const g = charsOf(text);
  const n = g.chars.length;
  const kind = (p) => classOf(g.chars[p], big);
  let p = positionOf(g, index);
  if (p >= n) return text.length;
  const own = kind(p);
  if (own !== BLANK && own !== LINE_BREAK) while (p < n && kind(p) === own) p++;
  while (p < n) {
    const k = kind(p);
    if (k === BLANK) p++;
    else if (k === LINE_BREAK) {
      p++;
      if (p < n && kind(p) === LINE_BREAK) break;
    } else break;
  }
  return g.at[p];
}

/** `b`: the start of this word, or of the one before, an empty line counting as one. */
function wordBack(text, index, big) {
  const g = charsOf(text);
  const kind = (p) => classOf(g.chars[p], big);
  let p = positionOf(g, index);
  if (p <= 0) return 0;
  p--;
  while (p > 0) {
    const k = kind(p);
    if (k === BLANK) p--;
    else if (k === LINE_BREAK) {
      if (kind(p - 1) === LINE_BREAK) return g.at[p];
      p--;
    } else break;
  }
  const own = kind(p);
  if (own === BLANK || own === LINE_BREAK) return g.at[p];
  while (p > 0 && kind(p - 1) === own) p--;
  return g.at[p];
}

/** `e`: the end of this word, or of the next one. */
function wordEndForward(text, index, big) {
  const g = charsOf(text);
  const n = g.chars.length;
  if (n === 0) return 0;
  const kind = (p) => classOf(g.chars[p], big);
  let p = positionOf(g, index) + 1;
  while (p < n && (kind(p) === BLANK || kind(p) === LINE_BREAK)) p++;
  if (p >= n) return g.at[n - 1];
  const own = kind(p);
  while (p + 1 < n && kind(p + 1) === own) p++;
  return g.at[p];
}

/** Where `cw` changes to from a word: the end of this word, then of the next ones. */
function changeWordEnd(text, index, big, count) {
  const g = charsOf(text);
  const n = g.chars.length;
  const kind = (p) => classOf(g.chars[p], big);
  let p = positionOf(g, index);
  const own = kind(p);
  while (p + 1 < n && kind(p + 1) === own) p++;
  let to = g.at[p];
  for (let i = 1; i < count; i++) to = wordEndForward(text, to, big);
  return to;
}

/**
 * `f`, `F`, `t` or `T`: the `count`th `char` after or before `from` on its line, or just before
 * or after it. `again`, for `;` and `,`, lets a `t` or `T` next to its character look past it.
 */
function findChar(text, from, kind, char, count, again) {
  const start = lineStart(text, from);
  const end = lineEnd(text, from);
  const forward = kind === "f" || kind === "t";
  const till = kind === "t" || kind === "T";
  let at = from;
  if (till && again) at = forward ? Math.min(nextBoundary(text, at), end) : Math.max(previousBoundary(text, at), start);
  let found = -1;
  for (let i = 0; i < count; i++) {
    if (forward) {
      found = at < end ? text.indexOf(char, nextBoundary(text, at)) : -1;
      if (found < 0 || found >= end) return null;
    } else {
      found = at > start ? text.lastIndexOf(char, at - 1) : -1;
      if (found < start) return null;
    }
    at = found;
  }
  if (!till) return { to: found, inclusive: forward };
  return { to: forward ? previousBoundary(text, found) : nextBoundary(text, found), inclusive: forward };
}

const OPENING = "([{";
const CLOSING = ")]}";

/** `%`: the partner of the first bracket at or after `from` on its line, or null. */
function matchBracket(text, from) {
  const end = lineEnd(text, from);
  let at = from;
  while (at < end && !OPENING.includes(text[at]) && !CLOSING.includes(text[at])) at++;
  if (at >= end) return null;
  const opening = OPENING.indexOf(text[at]);
  if (opening >= 0) return closingOf(text, at, OPENING[opening], CLOSING[opening]);
  const closing = CLOSING.indexOf(text[at]);
  return enclosingOpening(text, at, OPENING[closing], CLOSING[closing]);
}

/** The bracket that closes the one opening at `at`, or null. */
function closingOf(text, at, open, close) {
  let depth = 0;
  for (let i = at + 1; i < text.length; i++) {
    if (text[i] === open) depth++;
    else if (text[i] === close) {
      if (depth === 0) return i;
      depth--;
    }
  }
  return null;
}

/** The nearest `open` before `index` not closed before it, or null. */
function enclosingOpening(text, index, open, close) {
  let depth = 0;
  for (let i = index - 1; i >= 0; i--) {
    if (text[i] === close) depth++;
    else if (text[i] === open) {
      if (depth === 0) return i;
      depth--;
    }
  }
  return null;
}

const BRACKET_OBJECTS = {
  "(": "()",
  ")": "()",
  b: "()",
  "[": "[]",
  "]": "[]",
  "{": "{}",
  "}": "{}",
  B: "{}",
  "<": "<>",
  ">": "<>",
};

/** The text object `kind` at `cursor`, inner or "a", as `[start, end]`, or null. */
export function textObject(text, cursor, { kind, inner }, count = 1) {
  if (kind === "w" || kind === "W") return wordObject(text, cursor, inner, kind === "W", count);
  if (kind === '"' || kind === "'" || kind === "`") return quoteObject(text, cursor, kind, inner);
  const pair = BRACKET_OBJECTS[kind];
  return pair ? bracketObject(text, cursor, pair[0], pair[1], inner, count) : null;
}

/**
 * `iw` and `aw`: the word at the cursor, or the blanks there. `aw` takes the blanks after the
 * word too, or those before it when none follow; on blanks it takes them and the word after.
 */
function wordObject(text, cursor, inner, big, count) {
  const g = charsOf(text);
  const first = positionOf(g, lineStart(text, cursor));
  const last = positionOf(g, lineEnd(text, cursor));
  if (last === first) return null;
  const kind = (p) => classOf(g.chars[p], big);
  const runStart = (p) => {
    const own = kind(p);
    while (p > first && kind(p - 1) === own) p--;
    return p;
  };
  const runEnd = (p) => {
    const own = kind(p);
    while (p + 1 < last && kind(p + 1) === own) p++;
    return p + 1;
  };
  const p = Math.min(positionOf(g, cursor), last - 1);
  let start = runStart(p);
  let end = runEnd(p);
  if (inner) {
    for (let i = 1; i < count && end < last; i++) end = runEnd(end);
  } else if (kind(p) === BLANK) {
    for (let i = 0; i < count && end < last; i++) {
      if (i > 0 && kind(end) === BLANK) end = runEnd(end);
      if (end < last) end = runEnd(end);
    }
  } else {
    let trailing = false;
    for (let i = 0; i < count; i++) {
      if (i > 0) {
        if (end >= last) break;
        end = runEnd(end);
      }
      trailing = end < last && kind(end) === BLANK;
      if (trailing) end = runEnd(end);
    }
    if (!trailing && start > first && kind(start - 1) === BLANK) start = runStart(start - 1);
  }
  return [g.at[start], g.at[end]];
}

/**
 * `i"`, `a"` and the like, on the cursor's line: the quotes around the cursor, or the pair on
 * it, or else the first pair after it. `a` takes the blanks after the closing quote too, or
 * those before the opening one when none follow.
 */
function quoteObject(text, cursor, quote, inner) {
  const start = lineStart(text, cursor);
  const end = lineEnd(text, cursor);
  const quotes = [];
  for (let i = start; i < end; i++) {
    if (text[i] === quote && !(i > start && text[i - 1] === "\\")) quotes.push(i);
  }
  let open;
  let close;
  const on = quotes.indexOf(cursor);
  if (on >= 0) [open, close] = on % 2 === 0 ? [quotes[on], quotes[on + 1]] : [quotes[on - 1], quotes[on]];
  else {
    const before = quotes.filter((i) => i < cursor).at(-1);
    const after = quotes.findIndex((i) => i > cursor);
    if (after < 0) return null;
    [open, close] = before === undefined ? [quotes[after], quotes[after + 1]] : [before, quotes[after]];
  }
  if (open === undefined || close === undefined) return null;
  if (inner) return [open + 1, close];
  let from = open;
  let to = close + 1;
  if (to < end && isBlank(text, to)) while (to < end && isBlank(text, to)) to++;
  else while (from > start && isBlank(text, from - 1)) from--;
  return [from, to];
}

/** `i(`, `a(` and the like: the `count`th pair of brackets around the cursor, across lines. */
function bracketObject(text, cursor, open, close, inner, count) {
  // On an opening bracket, its own pair; else the pair the cursor is in, or that it closes.
  let opening = text[cursor] === open ? cursor : enclosingOpening(text, cursor, open, close);
  for (let i = 1; i < count && opening !== null; i++) opening = enclosingOpening(text, opening, open, close);
  if (opening === null) return null;
  const closing = closingOf(text, opening, open, close);
  if (closing === null) return null;
  return inner ? [opening + 1, closing] : [opening, closing + 1];
}

/** Each character's case turned over, as `~` does. */
function toggleCase(text) {
  return splitChars(text)
    .map((char) => {
      const upper = char.toUpperCase();
      return char === upper ? char.toLowerCase() : upper;
    })
    .join("");
}
