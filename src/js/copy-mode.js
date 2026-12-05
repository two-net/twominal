// Copy mode (§4.7.2): Vim's keys over the scrollback. ⌘⇧C puts a keyboard cursor where the
// terminal's is, and the view stops following output (VIM-10). The motions of Appendix B move it,
// with counts, and `/`, `?`, `n` and `N` search (VIM-11). `v`, `V` and ⌃V select characters,
// lines or a block, and `y` copies, alone or with a motion, then leaves; Esc or `q` leaves without
// copying (VIM-12). `[[` and `]]` go to the previous and next prompt (VIM-13), and `gx` shows the
// link or path under the cursor, then opens it the second time (VIM-14, SEC-06).
//
// The cursor, the selection and the search live in the session, next to the text, so they stay
// on it as output arrives. This module only reads keys: it turns them into the commands the
// session's copy mode takes. Typed characters arrive as text, through the input element, so
// keyboard layouts and dead keys work for `f`, `t` and search patterns as everywhere else.
//
// This module is plain data and pure functions, tested without a window.

import { MAX_COUNT, controlLetter, isEscape, splitChars } from "./vim.js";

/** Keys that aren't characters, as the tokens they are read as. */
const SPECIAL_KEYS = {
  Enter: "<CR>",
  Backspace: "<BS>",
  ArrowLeft: "<Left>",
  ArrowRight: "<Right>",
  ArrowUp: "<Up>",
  ArrowDown: "<Down>",
  Home: "<Home>",
  End: "<End>",
  PageUp: "<PageUp>",
  PageDown: "<PageDown>",
};
const MODIFIER_KEYS = new Set(["Shift", "Control", "Alt", "Meta", "CapsLock", "Fn"]);

/** Keys that act as others, as in Vim's Normal mode. */
const ALIASES = {
  "<Left>": "h",
  "<BS>": "h",
  "<Right>": "l",
  " ": "l",
  "<Up>": "k",
  "<Down>": "j",
  "<Home>": "0",
  "<End>": "$",
  "<PageUp>": "<C-b>",
  "<PageDown>": "<C-f>",
};

const MOTIONS = {
  h: { type: "left" },
  l: { type: "right" },
  k: { type: "up" },
  j: { type: "down" },
  w: { type: "word", big: false },
  W: { type: "word", big: true },
  b: { type: "back", big: false },
  B: { type: "back", big: true },
  e: { type: "end", big: false },
  E: { type: "end", big: true },
  0: { type: "lineStart" },
  "^": { type: "firstNonBlank" },
  $: { type: "lineEnd" },
  ";": { type: "repeatFind", reverse: false },
  ",": { type: "repeatFind", reverse: true },
  "%": { type: "bracket" },
  G: { type: "bottom" },
  H: { type: "screenTop" },
  M: { type: "screenMiddle" },
  L: { type: "screenBottom" },
  n: { type: "searchNext", reverse: false },
  N: { type: "searchNext", reverse: true },
};

/** Keys that take a second one to make a motion. */
const PAIRS = {
  g: { g: { type: "top" } },
  "[": { "[": { type: "promptBack" } },
  "]": { "]": { type: "promptForward" } },
};

const PAGES = { "<C-u>": "halfUp", "<C-d>": "halfDown", "<C-b>": "up", "<C-f>": "down" };
const VISUAL_KINDS = { v: "chars", V: "line", "<C-v>": "block" };

/** A key that is a character, not a token such as `<CR>`. */
const isChar = (key) => !(key.length > 1 && key.startsWith("<") && key.endsWith(">"));

/**
 * Reads the keys of a copy mode command: `{command}` once complete (null if they make none),
 * `{search: {backward, count}}` for `/` and `?`, which go on to read a pattern, or `{more, char}`
 * while more are to come, `char` when the next is a character to find. With a selection being
 * made (`visual`), `y` copies it.
 */
export function parseCopy(keys, visual = false) {
  let i = 0;
  const more = (char = false) => ({ more: true, char });
  const count = () => {
    let digits = "";
    while (i < keys.length && /^\d$/.test(keys[i]) && (digits || keys[i] !== "0")) digits += keys[i++];
    return digits ? Math.min(Number(digits), MAX_COUNT) : 0;
  };
  /** A motion from key `k`: an object, "more" or "char" while incomplete, or null. */
  const motion = (k) => {
    if (k in MOTIONS) return MOTIONS[k];
    if ("fFtT".includes(k) && k.length === 1) {
      if (i >= keys.length) return "char";
      const target = keys[i++];
      return isChar(target) ? { type: "find", target, back: k === "F" || k === "T", till: k === "t" || k === "T" } : null;
    }
    if (k in PAIRS) return i < keys.length ? (PAIRS[k][keys[i++]] ?? null) : "more";
    return null;
  };
  const finish = (found, wrap) => {
    if (found === "char") return more(true);
    if (found === "more") return more();
    return { command: found ? wrap(found) : null };
  };
  const key = () => {
    const raw = keys[i++];
    return ALIASES[raw] ?? raw;
  };

  const first = count();
  if (i >= keys.length) return more();
  const raw = keys[i];
  const k = key();
  // Esc and ⌃C leave copy mode, or drop the keys of a command begun.
  if (raw === "<Esc>" || raw === "<C-c>") return { command: i === 1 ? { type: "leave" } : null };
  if (k === "q") return { command: { type: "leave" } };
  if (k === "/" || k === "?") return { search: { backward: k === "?", count: first } };
  if (k in VISUAL_KINDS) return { command: { type: "visual", kind: VISUAL_KINDS[k] } };
  if (k in PAGES) return { command: { type: "scroll", page: PAGES[k], count: first } };
  if (k === "<CR>") return { command: { type: "open", confirm: true } };
  if (k === "g" && keys[i] === "x") return { command: { type: "open", confirm: false } };
  if (k === "Y") return { command: { type: "yank", motion: visual ? null : { type: "line" }, count: first } };
  if (k === "y") {
    if (visual) return { command: { type: "yank", motion: null, count: 0 } };
    const second = count();
    if (i >= keys.length) return more();
    const total = first || second ? Math.min((first || 1) * (second || 1), MAX_COUNT) : 0;
    if (keys[i] === "<Esc>" || keys[i] === "<C-c>") return { command: null };
    const m = key();
    if (m === "y") return { command: { type: "yank", motion: { type: "line" }, count: total } };
    return finish(motion(m), (mo) => ({ type: "yank", motion: mo, count: total }));
  }
  return finish(motion(k), (mo) => ({ type: "move", motion: mo, count: first }));
}

/**
 * The key part of `event`, as `parseCopy` reads it, or null for a key copy mode ignores.
 */
function tokenOf(event) {
  if (isEscape(event)) return "<Esc>";
  if (event.ctrlKey && !event.altKey) {
    const letter = controlLetter(event);
    return /^[a-z]$/.test(letter) ? `<C-${letter}>` : null;
  }
  if (event.altKey) return null;
  return SPECIAL_KEYS[event.key] ?? null;
}

/**
 * Reads copy mode's keys for one tab. Each call returns `{commands, leave}`: the commands for the
 * session, in order, and whether copy mode ends with them, so keys after go elsewhere at once.
 */
export class CopyKeys {
  constructor() {
    /** Keys of a command not finished yet, such as `2y` or `f`. */
    this.keys = [];
    /** The search pattern being typed after `/` or `?`: `{backward, count, text}`. */
    this.pattern = null;
    /** The kind of selection being made, as far as the keys know: "chars", "line", "block" or null. */
    this.visual = null;
  }

  /**
   * Who takes a key press: "copy" for keys this reads from the press itself, "text" for
   * characters, which arrive as text, or null for ⌘ shortcuts and modifiers. Every other key is
   * swallowed: none reaches the program while copy mode is on.
   *
   * @param {KeyboardEvent} event
   * @param {{optionAsMeta?: boolean}} context
   */
  takes(event, { optionAsMeta = false } = {}) {
    const { key, ctrlKey: ctrl, altKey: alt, metaKey: cmd } = event;
    if (cmd || MODIFIER_KEYS.has(key)) return null;
    const typed = splitChars(key).length === 1 && !ctrl && !(alt && optionAsMeta);
    return typed ? "text" : "copy";
  }

  /** A key press `takes` gave to copy mode. */
  keydown(event) {
    const token = tokenOf(event);
    return this.feed(token ? [token] : []);
  }

  /** Typed text, a character at a time. */
  type(text) {
    return this.feed(splitChars(text));
  }

  /** Pasted text goes into a search pattern being typed, and nowhere else. */
  paste(text) {
    if (!this.pattern) return { commands: [], leave: false };
    this.pattern.text += text.replace(/[\r\n]+/g, " ");
    return { commands: [], leave: false };
  }

  /** The search being typed, as it shows: `/pattern` or `?pattern`, or null. */
  get prompt() {
    return this.pattern ? `${this.pattern.backward ? "?" : "/"}${this.pattern.text}` : null;
  }

  /** The keys of a command begun, such as `2y`, for the indicator. */
  get pending() {
    return this.keys.join("");
  }

  feed(tokens) {
    const commands = [];
    let leave = false;
    for (const token of tokens) {
      if (leave) break;
      if (this.pattern) {
        const command = this.patternKey(token);
        if (command) commands.push(command);
        continue;
      }
      this.keys.push(token);
      const result = parseCopy(this.keys, this.visual !== null);
      if (result.more) continue;
      this.keys = [];
      if (result.search) {
        this.pattern = { ...result.search, text: "" };
        continue;
      }
      const command = result.command;
      if (!command) continue;
      commands.push(command);
      if (command.type === "visual") this.visual = this.visual === command.kind ? null : command.kind;
      if (command.type === "leave" || command.type === "yank") {
        leave = true;
        this.visual = null;
      }
    }
    return { commands, leave };
  }

  /** A key while a search pattern is typed: ↩ searches, Esc or ⌫ on nothing cancels. */
  patternKey(token) {
    const pattern = this.pattern;
    if (token === "<CR>") {
      this.pattern = null;
      return { type: "search", pattern: pattern.text, backward: pattern.backward, count: pattern.count };
    }
    if (token === "<Esc>" || token === "<C-c>" || (token === "<BS>" && !pattern.text)) this.pattern = null;
    else if (token === "<BS>") pattern.text = splitChars(pattern.text).slice(0, -1).join("");
    else if (token === "<C-u>") pattern.text = "";
    else if (isChar(token)) pattern.text += token;
    return null;
  }
}
