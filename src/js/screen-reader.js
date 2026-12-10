// Screen readers (USA-05): the terminal's text, a line to a row, for VoiceOver to read, and new
// output said as it comes, without the echo of what the user typed. What to say, and when, is
// worked out here from the rows' text; the page shows it in `ScreenText` and says it through
// `Announcer`.

import { FLAG, runCells } from "./cells.js";
import { rowText } from "./terminal-view.js";

/** Announce once output has paused this long, */
export const PAUSE_MS = 150;
/** or once the first unannounced output has waited this long. */
export const MAX_WAIT_MS = 1000;
/** At most this many lines and characters at once; the rest is counted. */
export const MAX_LINES = 10;
export const MAX_CHARS = 1000;
/** Announcements in a row that the wait forced, before output counts as streaming. */
export const STREAMING_AFTER = 3;
/** How long typed text waits for its echo. */
export const ECHO_MS = 2000;
/** The screen text is written at most this often. */
export const UPDATE_MS = 100;
/** How long announcements stay in the live region after the last one, in milliseconds. */
export const ANNOUNCEMENT_MS = 10_000;

/** The parts of `runs` within cells `from` to `to`. A wide character cut in two is left out. */
export function clipRuns(runs, from, to = Infinity) {
  const clipped = [];
  for (const run of runs ?? []) {
    const [start, text, ...style] = run;
    const cells = runCells(run);
    const end = start + cells;
    if (end <= from || start >= to) continue;
    if (start >= from && end <= to) {
      clipped.push(run);
      continue;
    }
    if (cells !== text.length) continue;
    const a = Math.max(from, start) - start;
    const b = Math.min(to, end) - start;
    clipped.push([start + a, text.slice(a, b), ...style]);
  }
  return clipped;
}

/**
 * A row's text as a screen reader reads it. Where the smart command line shows over the row,
 * `line` says what it covers, cells `start` to `end`, and gives its runs, which take the place of
 * the row's own there. Its suggestion is given apart, so it never reads as typed text.
 *
 * @returns {{text: string, suggestion: string}}
 */
export function screenRow(runs, line = null) {
  if (!line) return { text: rowText(runs), suggestion: "" };
  const suggested = (run) => run[4] & FLAG.SUGGESTION;
  const typed = line.runs.filter((run) => !suggested(run));
  const suggestion = line.runs
    .filter(suggested)
    .map((run) => run[1])
    .join("")
    .trim();
  const text = rowText([...clipRuns(runs, 0, line.start), ...typed, ...clipRuns(runs, line.end)]);
  return { text, suggestion };
}

/**
 * What is new on a screen whose rows read `before` and now `after` (USA-05). Output that
 * scrolled moves the old rows up: the shift that lines up the most rows is taken, the smallest of
 * equals, and the rows it brings in are new. A row that only grew, as a prompt does when its
 * command is echoed, lines up too, though less than one unchanged. A row changed in place gives what was added to its
 * end, or else the whole row, marked as rewritten, as a progress bar is: so a screen that shares
 * no row with the last is read whole once it settles. Blank rows, and rows that only got shorter,
 * say nothing.
 *
 * While the user types (`typing`), the cursor's row says only what was added before the cursor,
 * so text a line editor moves along to its right isn't read again.
 *
 * @param {string[]} before
 * @param {string[]} after
 * @param {{cursor?: [number, number] | null, typing?: boolean}} options
 * @returns {{text: string, row: number, rewritten: boolean}[]}
 */
export function newLines(before, after, { cursor = null, typing = false } = {}) {
  const rows = after.length;
  let shift = 0;
  let best = 0;
  for (let k = 0; k < rows; k++) {
    let score = 0;
    for (let i = 0; i + k < rows; i++) {
      const now = after[i];
      const was = before[i + k];
      if (now && now === was) score += 2;
      else if (now && was && now.startsWith(was)) score += 1;
    }
    if (score > best) {
      best = score;
      shift = k;
    }
  }
  const lines = [];
  for (let row = 0; row < rows; row++) {
    let now = after[row] ?? "";
    let was = row + shift < before.length ? (before[row + shift] ?? "") : "";
    if (typing && cursor && row === cursor[0]) {
      now = now.slice(0, cursor[1]);
      was = was.slice(0, cursor[1]);
    }
    if (!now || now === was) continue;
    if (row + shift >= before.length) {
      lines.push({ text: now, row, rewritten: false });
    } else if (now.startsWith(was)) {
      lines.push({ text: now.slice(was.length), row, rewritten: false });
    } else if (!(typing && cursor && row === cursor[0]) && !was.startsWith(now)) {
      lines.push({ text: now, row, rewritten: true });
    }
  }
  return lines;
}

/**
 * Text sent to the program by typing or pasting, waiting for its echo, so that what the user
 * typed isn't read back to them: VoiceOver says the keys already.
 */
export class EchoBuffer {
  constructor(now = () => Date.now()) {
    this.now = now;
    /** `[char, sent]`, oldest first. */
    this.chars = [];
  }

  /** Text that went to the program; line breaks and control characters echo as nothing to say. */
  add(text) {
    const sent = this.now();
    for (const char of text) {
      if (char >= " " && char !== "\x7f") this.chars.push([char, sent]);
    }
  }

  get empty() {
    this.expire();
    return this.chars.length === 0;
  }

  expire() {
    const since = this.now() - ECHO_MS;
    while (this.chars.length && this.chars[0][1] < since) this.chars.shift();
  }

  /** `text` without its leading echo, past any blanks before it: what is left to say. */
  consume(text) {
    this.expire();
    let i = text.length - text.trimStart().length;
    const chars = [...text.slice(i)];
    let used = 0;
    while (used < chars.length && this.chars.length && this.chars[0][0] === chars[used]) {
      this.chars.shift();
      used++;
    }
    return chars.slice(used).join("");
  }
}

/** Up to `MAX_LINES` and `MAX_CHARS` of `lines`, the last of them, saying how many more there were. */
export function announcementText(lines) {
  const kept = [];
  let chars = 0;
  for (let i = lines.length - 1; i >= 0 && kept.length < MAX_LINES; i--) {
    const line = lines[i];
    if (chars + line.length > MAX_CHARS) {
      if (kept.length === 0) kept.unshift(line.slice(0, MAX_CHARS));
      break;
    }
    kept.unshift(line);
    chars += line.length;
  }
  const more = lines.length - kept.length;
  const counted = more === 1 ? "1 more line." : `${more} more lines.`;
  return [...(more > 0 ? [counted] : []), ...kept].join("\n");
}

/**
 * When to say new output (USA-05): `PAUSE_MS` after the last of it, or `MAX_WAIT_MS` after the
 * first not yet said, whichever comes first. After `STREAMING_AFTER` announcements in a row that
 * the wait forced, "Output continuing." is said once, and then nothing until output pauses, when
 * its last lines are read. A row rewritten in place, such as a progress bar, is read only at a
 * pause, as it stands then.
 */
export class Pacer {
  constructor() {
    this.lines = [];
    /** Rewritten rows' text, by row, the latest only. */
    this.rewritten = new Map();
    this.first = null;
    this.last = null;
    this.forced = 0;
    this.streaming = false;
  }

  /** New `lines`, as `newLines` gives them, came at `now`. */
  add(lines, now) {
    if (!lines.length) return;
    for (const line of lines) {
      if (line.rewritten) {
        this.rewritten.set(line.row, line.text);
      } else {
        this.lines.push(line.text);
        this.first ??= now;
      }
    }
    this.last = now;
  }

  /** When something is next due, or null when nothing waits. */
  due() {
    if (!this.lines.length && !this.rewritten.size) return null;
    const pause = this.last + PAUSE_MS;
    return this.first === null ? pause : Math.min(pause, this.first + MAX_WAIT_MS);
  }

  /** What to say at `now`, or null: nothing is due, or nothing should be said. */
  take(now) {
    const due = this.due();
    if (due === null || now < due) return null;
    if (now >= this.last + PAUSE_MS) {
      const lines = [...this.lines, ...this.rewritten.values()].filter((line) => line.trim());
      this.reset();
      return lines.length ? announcementText(lines) : null;
    }
    // Output goes on: what came so far, but for rewritten rows, which wait for the pause.
    const lines = this.lines.filter((line) => line.trim());
    this.lines = [];
    this.first = null;
    if (!lines.length) return null;
    this.forced++;
    if (this.forced <= STREAMING_AFTER) return announcementText(lines);
    if (this.streaming) return null;
    this.streaming = true;
    return "Output continuing.";
  }

  /** Forgets what waits, as when the screen is read afresh. */
  reset() {
    this.lines = [];
    this.rewritten.clear();
    this.first = null;
    this.last = null;
    this.forced = 0;
    this.streaming = false;
  }
}

/** A row's characters with the cell each starts at. */
function cells(runs) {
  const chars = [];
  for (const run of runs ?? []) {
    const [start, text] = run;
    if (runCells(run) !== text.length) {
      chars.push([start, text]);
      continue;
    }
    for (let i = 0; i < text.length; i++) chars.push([start + i, text[i]]);
  }
  return chars;
}

/** The character at cell `col` of a row, as a screen reader names it. */
export function charAt(runs, col) {
  const char = cells(runs).find(([start, text]) => col >= start && col < start + (text.length > 1 ? 2 : 1))?.[1];
  if (char === undefined) return "blank";
  return char === " " ? "space" : char;
}

/** The word at cell `col` of a row: the characters around it that aren't blanks. */
export function wordAt(runs, col) {
  const chars = cells(runs);
  const at = (c) => chars.find(([start]) => start === c)?.[1] ?? " ";
  if (!at(col).trim()) return charAt(runs, col);
  let from = col;
  let to = col;
  while (from > 0 && at(from - 1).trim()) from--;
  while (at(to + 1).trim()) to++;
  return rowText(clipRuns(runs, from, to + 1)).trim();
}

/** Copy mode's keys that move along the line by a character, or to one. */
const CHARACTER_KEYS = new Set(["h", "l", "f", "F", "t", "T", ";", ",", "0", "^", "$", "ArrowLeft", "ArrowRight"]);
/** Those that move by a word. */
const WORD_KEYS = new Set(["w", "b", "e", "W", "B", "E"]);

/**
 * What copy mode says as its cursor moves (USA-05): to another line, or as the view scrolled, the
 * line it is on, or "blank"; along a line, the word it is on for the word keys, and else the
 * character, "space" for a space.
 *
 * @param {{key: string, from: [number, number] | null, to: [number, number], scrolled: boolean, rows: Array}} move
 *   `rows` are the view's rows as runs.
 */
export function copyAnnouncement({ key, from, to, scrolled = false, rows }) {
  const [row, col] = to;
  const runs = rows[row];
  if (!from || scrolled || from[0] !== row || !(CHARACTER_KEYS.has(key) || WORD_KEYS.has(key))) {
    return rowText(runs) || "blank";
  }
  if (from[1] === col) return null;
  return WORD_KEYS.has(key) ? wordAt(runs, col) : charAt(runs, col);
}

/** Runs `fn` once the next frame has painted, so reading never holds up drawing (PERF-03). */
export function afterPaint(fn) {
  requestAnimationFrame(() => setTimeout(fn, 0));
}

/**
 * The screen as text for screen readers: a line of plain text over each drawn row, where
 * VoiceOver reads it line by line, its outline on the row itself. The text is transparent, and
 * the drawn rows are hidden from screen readers, so each line is read once.
 */
export class ScreenText {
  constructor(doc, parent) {
    this.doc = doc;
    this.element = doc.createElement("div");
    this.element.className = "screen-text";
    this.element.setAttribute("role", "region");
    this.element.setAttribute("aria-label", "Terminal screen");
    parent.prepend(this.element);
    /** `{element, text, suggestion}` for each row: its text node, and its suggestion's span. */
    this.rows = [];
  }

  /** Shows `rows`, each `{text, suggestion}`, changing only the rows that changed. */
  update(rows) {
    while (this.rows.length < rows.length) {
      const element = this.doc.createElement("div");
      element.style.setProperty("--row", String(this.rows.length));
      const text = this.doc.createTextNode("");
      element.append(text);
      this.element.append(element);
      this.rows.push({ element, text, suggestion: null });
    }
    while (this.rows.length > rows.length) this.rows.pop().element.remove();
    rows.forEach(({ text, suggestion }, i) => {
      const shown = this.rows[i];
      if (shown.text.data !== text) shown.text.data = text;
      const said = suggestion ? `suggestion: ${suggestion}` : "";
      if (said === (shown.suggestion?.textContent ?? "")) return;
      if (!said) {
        shown.suggestion.remove();
        shown.suggestion = null;
        return;
      }
      if (!shown.suggestion) {
        shown.suggestion = this.doc.createElement("span");
        shown.suggestion.className = "screen-suggestion";
        shown.element.append(shown.suggestion);
      }
      shown.suggestion.textContent = said;
    });
  }
}

/**
 * Says things through the window's live region: each a new element in it, so the same words
 * twice are said twice. The last few stay.
 */
export class Announcer {
  constructor(element) {
    this.element = element;
    this.clearing = null;
  }

  say(text) {
    if (!text) return;
    const item = this.element.ownerDocument.createElement("div");
    item.textContent = text;
    this.element.append(item);
    while (this.element.childElementCount > 3) this.element.firstElementChild.remove();
    // Once said, they go, so reading the window line by line ends with the screen.
    clearTimeout(this.clearing);
    this.clearing = setTimeout(() => this.element.replaceChildren(), ANNOUNCEMENT_MS);
  }
}

/**
 * One tab's reading: its screen text, written at most every `UPDATE_MS` once the view has
 * painted, and what is new on its screen said through `say`, without the echo of typing, paced.
 *
 * `context()` gives a key for what reading depends on, such as the screen's size, or null while
 * output isn't said: the setting is off, the tab is in the background, a full-screen program
 * runs, the view is scrolled back. When it changes, what shows is taken as read, silently.
 */
export class Reader {
  /**
   * @param {{view: object, screenText: ScreenText, say: (text: string) => void, context: () => string | null}} parts
   *   `view` is the tab's TerminalView: its rows' runs, the command line over them, its cursor.
   */
  constructor({ view, screenText, say, context }) {
    this.view = view;
    this.screenText = screenText;
    this.say = say;
    this.context = context;
    this.echo = new EchoBuffer(() => performance.now());
    this.pacer = new Pacer();
    this.baseline = null;
    this.key = null;
    this.updated = -Infinity;
    this.waiting = false;
    this.sayTimer = 0;
    this.stopped = false;
  }

  /** What shows changed: the screen, or the command line over it. */
  changed() {
    if (this.waiting || this.stopped) return;
    this.waiting = true;
    const wait = Math.max(0, this.updated + UPDATE_MS - performance.now());
    setTimeout(() => afterPaint(() => this.update()), wait);
  }

  update() {
    this.waiting = false;
    if (this.stopped) return;
    this.updated = performance.now();
    const view = this.view;
    const covers = view.lineCovers ?? new Map();
    this.screenText.update(view.rowRuns.map((runs, row) => screenRow(runs, covers.get(row))));

    const screen = view.rowRuns.map(rowText);
    const key = this.context();
    if (key === null || key !== this.key || !this.baseline) {
      if (key !== this.key) this.pacer.reset();
      this.key = key;
      this.baseline = screen;
      return;
    }
    const cursor = view.frameCursor ? [view.frameCursor[0], view.frameCursor[1]] : null;
    const lines = newLines(this.baseline, screen, { cursor, typing: !this.echo.empty })
      .map((line) => ({ ...line, text: this.echo.consume(line.text) }))
      .filter((line) => line.text.trim());
    this.baseline = screen;
    this.pacer.add(lines, performance.now());
    this.sayWhenDue();
  }

  sayWhenDue() {
    clearTimeout(this.sayTimer);
    const due = this.pacer.due();
    if (due === null) return;
    this.sayTimer = setTimeout(() => {
      if (this.stopped) return;
      if (this.context() === this.key && this.key !== null) {
        const text = this.pacer.take(performance.now());
        if (text) this.say(text);
      } else {
        this.pacer.reset();
      }
      this.sayWhenDue();
    }, Math.max(0, due - performance.now()));
  }

  /** Takes what shows as read, as when the tab comes to the front. */
  reset() {
    this.baseline = null;
    this.pacer.reset();
    clearTimeout(this.sayTimer);
  }

  stop() {
    this.stopped = true;
    clearTimeout(this.sayTimer);
  }
}
