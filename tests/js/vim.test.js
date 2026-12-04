import assert from "node:assert/strict";
import { test } from "node:test";

import { CommandLine } from "../../src/js/command-line.js";
import { Vim, parse } from "../../src/js/vim.js";

// Keys that aren't text, as the tests write them.
const NAMED = {
  "<Esc>": { key: "Escape", code: "Escape" },
  "<CR>": { key: "Enter", code: "Enter" },
  "<BS>": { key: "Backspace", code: "Backspace" },
  "<Del>": { key: "Delete", code: "Delete" },
  "<Left>": { key: "ArrowLeft", code: "ArrowLeft" },
  "<Right>": { key: "ArrowRight", code: "ArrowRight" },
  "<Up>": { key: "ArrowUp", code: "ArrowUp" },
  "<Down>": { key: "ArrowDown", code: "ArrowDown" },
  "<Home>": { key: "Home", code: "Home" },
  "<End>": { key: "End", code: "End" },
  "<C-r>": { key: "r", code: "KeyR", ctrlKey: true },
  "<C-[>": { key: "[", code: "BracketLeft", ctrlKey: true },
  "<C-v>": { key: "v", code: "KeyV", ctrlKey: true },
  "<C-l>": { key: "l", code: "KeyL", ctrlKey: true },
};

const keyEvent = (event) => ({ ctrlKey: false, altKey: false, shiftKey: false, metaKey: false, ...event });

/**
 * Sends `keys` to `vim` editing `line` as main.js does: named keys such as `<Esc>` as key presses,
 * everything else as typed text. Returns the effects, with `type` effects acted on in turn.
 */
function press(vim, line, keys, context = {}) {
  const effects = [];
  for (const token of keys.match(/<[^>]+>|[^<]+|</g) ?? []) {
    if (NAMED[token]) {
      const event = keyEvent(NAMED[token]);
      const taker = vim.takes(event, context);
      if (taker === "vim") effects.push(...vim.keydown(event, line, context));
      else if (taker === null && event.key === "Backspace") line.edit("backspace");
      else if (taker === null && event.key === "ArrowLeft") line.edit("left");
      continue;
    }
    let text = token;
    while (text) {
      const found = vim.type(text, line, context);
      const rest = found.at(-1)?.type;
      effects.push(...found.filter((effect) => !effect.type));
      text = rest ?? "";
    }
  }
  return effects;
}

/** A line holding `text` with the cursor at `cursor`, in Vim's `mode`. */
function setup(text = "", cursor = text.length, { mode = "normal", escapeKeys = "" } = {}) {
  const line = new CommandLine(text, cursor);
  const vim = new Vim({ escapeKeys });
  vim.reset(line, mode);
  return { line, vim };
}

/** The line's text with `|` at the cursor. */
const shown = (line) => line.text.slice(0, line.cursor) + "|" + line.text.slice(line.cursor);

/** `keys` on `text` from `cursor` in Normal mode: the text with `|` at the cursor. */
function after(text, cursor, keys, options) {
  const { line, vim } = setup(text, cursor, options);
  press(vim, line, keys);
  return shown(line);
}

test("AT-12: echo hello world, Esc, daw leaves echo hello under a block cursor", () => {
  const { line, vim } = setup("", 0, { mode: "insert" });
  assert.equal(vim.shape, 2, "a bar in Insert mode");
  press(vim, line, "echo hello world<Esc>daw");
  assert.equal(line.text, "echo hello");
  assert.equal(vim.mode, "normal");
  assert.equal(vim.shape, 0, "a block in Normal mode");
  assert.equal(shown(line), "echo hell|o");
});

test("each prompt starts in the mode chosen, Insert by default (VIM-02)", () => {
  const line = new CommandLine();
  const vim = new Vim();
  vim.reset(line);
  assert.equal(vim.mode, "insert");
  assert.equal(line.onChar, false);
  vim.reset(line, "normal");
  assert.equal(vim.mode, "normal");
  assert.equal(line.onChar, true);
});

test("the cursor's shape and the indicator show the mode (VIM-04, UI-05)", () => {
  const { line, vim } = setup("abc", 1);
  assert.deepEqual([vim.shape, vim.indicator], [0, "normal"]);
  press(vim, line, "v");
  assert.deepEqual([vim.shape, vim.indicator], [0, "visual"]);
  press(vim, line, "<Esc>V");
  assert.deepEqual([vim.shape, vim.indicator], [0, "visual"]);
  press(vim, line, "<Esc>R");
  assert.deepEqual([vim.shape, vim.indicator], [1, "replace"]);
  press(vim, line, "<Esc>i");
  assert.deepEqual([vim.shape, vim.indicator], [2, "insert"]);
});

test("Esc leaves Insert mode at once, stepping back onto a character", () => {
  assert.equal(after("", 0, "abc<Esc>", { mode: "insert" }), "ab|c");
  assert.equal(after("abc", 0, "<Esc>", { mode: "insert" }), "|abc");
  assert.equal(after("", 0, "abc<C-[>", { mode: "insert" }), "ab|c", "⌃[ is Esc");
});

test("Esc and ⌃[ are Vim's; ⌥ and ⌃ keys stay the standard ones (VIM-05)", () => {
  const { vim } = setup("abc", 0, { mode: "insert" });
  const esc = keyEvent({ key: "Escape", code: "Escape" });
  const metaB = keyEvent({ key: "∫", code: "KeyB", altKey: true });
  const ctrlL = keyEvent({ key: "l", code: "KeyL", ctrlKey: true });
  const h = keyEvent({ key: "h", code: "KeyH" });
  const space = keyEvent({ key: " ", code: "Space" });
  assert.equal(vim.takes(esc), "vim");
  assert.equal(vim.takes(metaB, { optionAsMeta: true }), null);
  assert.equal(vim.takes(h), null, "Insert mode types");
  vim.mode = "normal";
  assert.equal(vim.takes(esc), "vim");
  assert.equal(vim.takes(h), "text", "Normal mode reads typed keys as text");
  assert.equal(vim.takes(space), "text");
  assert.equal(vim.takes(metaB, { optionAsMeta: true }), null, "⌥B still moves a word");
  assert.equal(vim.takes(metaB, { optionAsMeta: false }), "text", "⌥ as a character types it");
  assert.equal(vim.takes(ctrlL), null, "⌃L still clears the screen");
  assert.equal(vim.takes(keyEvent({ key: "r", code: "KeyR", ctrlKey: true })), "vim", "⌃R redoes");
  assert.equal(vim.takes(keyEvent({ key: "ArrowLeft", code: "ArrowLeft" })), "vim");
  assert.equal(vim.takes(keyEvent({ key: "z", code: "KeyZ", metaKey: true })), null, "⌘ goes to the menu");
  vim.mode = "replace";
  assert.equal(vim.takes(space), "text", "Space types over in Replace mode");
  assert.equal(vim.takes(keyEvent({ key: "Backspace", code: "Backspace" })), "vim");
});

test("motions move by character, word and line, with counts (VIM-03)", () => {
  assert.equal(after("one two three four", 0, "3w"), "one two three |four");
  assert.equal(after("one two", 0, "ll"), "on|e two");
  assert.equal(after("one two", 5, "hh"), "one| two");
  assert.equal(after("abc", 2, "l"), "ab|c", "l stops on the last character");
  assert.equal(after("foo bar", 0, "e"), "fo|o bar");
  assert.equal(after("foo bar", 0, "ee"), "foo ba|r");
  assert.equal(after("foo bar", 6, "b"), "foo |bar");
  assert.equal(after("foo bar", 6, "bb"), "|foo bar");
  assert.equal(after("a.b c", 0, "w"), "a|.b c");
  assert.equal(after("a.b c", 0, "W"), "a.b |c");
  assert.equal(after("a.b c", 4, "B"), "|a.b c");
  assert.equal(after("a.b cd", 0, "E"), "a.|b cd");
  assert.equal(after("  ab cd", 5, "0"), "|  ab cd");
  assert.equal(after("  ab cd", 5, "^"), "  |ab cd");
  assert.equal(after("  ab cd", 2, "$"), "  ab c|d");
  assert.equal(after("  ab cd", 5, "<Home>"), "|  ab cd");
  assert.equal(after("  ab cd", 2, "<End>"), "  ab c|d");
  assert.equal(after("one two", 0, " "), "o|ne two", "Space moves like l");
  assert.equal(after("one two", 0, "<Right><Right><Left>"), "o|ne two");
  assert.equal(after("foo bar", 0, "w"), "foo |bar");
  assert.equal(after("foo bar", 4, "w"), "foo ba|r", "w past the last word rests on the last character");
});

test("word motions cross the lines of a command, stopping at an empty one", () => {
  assert.equal(after("foo\nbar", 0, "w"), "foo\n|bar");
  assert.equal(after("foo\n\nbar", 0, "w"), "foo\n|\nbar");
  assert.equal(after("foo\n\nbar", 0, "ww"), "foo\n\n|bar");
  assert.equal(after("foo\n\nbar", 5, "b"), "foo\n|\nbar");
  assert.equal(after("foo\nbar", 4, "b"), "|foo\nbar");
});

test("f, F, t and T find a character on the line; ; and , repeat (VIM-03)", () => {
  assert.equal(after("a-b-c-d", 0, "f-"), "a|-b-c-d");
  assert.equal(after("a-b-c-d", 0, "f-;"), "a-b|-c-d");
  assert.equal(after("a-b-c-d", 0, "f-;,"), "a|-b-c-d");
  assert.equal(after("a-b-c-d", 0, "2f-"), "a-b|-c-d");
  assert.equal(after("a-b-c-d", 0, "t-"), "|a-b-c-d", "t stops before the character, here at once");
  assert.equal(after("a-b-c-d", 0, "2t-"), "a-|b-c-d");
  assert.equal(after("a-b-c-d", 0, "2t-;"), "a-b-|c-d", "; after t looks past the character next to it");
  assert.equal(after("a-b-c-d", 6, "F-"), "a-b-c|-d");
  assert.equal(after("a-b-c-d", 6, "T-;"), "a-b-|c-d");
  assert.equal(after("a-b-c-d", 0, "fz"), "|a-b-c-d", "a character not there moves nothing");
  assert.equal(after("ab\ncd", 0, "fc"), "|ab\ncd", "only on the cursor's line");
});

test("% jumps to the matching bracket", () => {
  assert.equal(after("echo $(ls (a))", 0, "%"), "echo $(ls (a)|)");
  assert.equal(after("echo $(ls (a))", 13, "%"), "echo $|(ls (a))");
  assert.equal(after("echo $(ls (a))", 10, "%"), "echo $(ls (a|))");
  assert.equal(after("{\n  x\n}", 0, "%"), "{\n  x\n|}");
});

test("gg and G go to the first and last line, or line N", () => {
  assert.equal(after("a\n  b\nc", 0, "G"), "a\n  b\n|c");
  assert.equal(after("a\n  b\nc", 6, "gg"), "|a\n  b\nc");
  assert.equal(after("a\n  b\nc", 0, "2G"), "a\n  |b\nc");
  assert.equal(after("a\n  b\nc", 0, "9G"), "a\n  b\n|c");
});

test("operators take motions, inclusive or not, and counts multiply (VIM-03)", () => {
  assert.equal(after("foo bar baz", 0, "dw"), "|bar baz");
  assert.equal(after("a b c d e f g", 0, "d2w"), "|c d e f g");
  assert.equal(after("a b c d e f g", 0, "2d3w"), "|g");
  assert.equal(after("foo bar", 0, "de"), "| bar");
  assert.equal(after("foo bar", 4, "db"), "|bar");
  assert.equal(after("foo bar", 2, "d0"), "|o bar");
  assert.equal(after("foo bar", 2, "d$"), "f|o");
  assert.equal(after("abcxdef", 0, "dfx"), "|def");
  assert.equal(after("abcxdef", 0, "dtx"), "|xdef");
  assert.equal(after("abcxdef", 3, "dFa"), "|xdef");
  assert.equal(after("echo (a b) c", 5, "d%"), "echo | c");
  assert.equal(after("foo bar\nbaz", 4, "dw"), "foo| \nbaz", "dw stops at the end of the line");
  assert.equal(after("one\ntwo\nthree", 4, "dj"), "|one");
  assert.equal(after("one\ntwo\nthree", 4, "dk"), "|three");
});

test("cw changes to the end of the word, as ce does", () => {
  assert.equal(after("foo bar", 0, "cwxy<Esc>"), "x|y bar");
  assert.equal(after("foo bar", 2, "cwX<Esc>"), "fo|X bar");
  assert.equal(after("a b c", 0, "c2wX<Esc>"), "|X c");
  assert.equal(after("foo  bar", 3, "cwX<Esc>"), "foo|Xbar", "on blanks it changes them");
});

test("dd, cc and yy take whole lines", () => {
  const { line, vim } = setup("foo\nbar\nbaz", 5);
  assert.deepEqual(press(vim, line, "dd"), [{ write: { text: "bar\n", linewise: true } }]);
  assert.equal(shown(line), "foo\n|baz");
  press(vim, line, "dd");
  assert.equal(shown(line), "|foo");
  press(vim, line, "dd");
  assert.equal(shown(line), "|");
  assert.equal(after("  foo\nbar", 0, "ccX<Esc>"), "|X\nbar");
  assert.equal(after("a\nb\nc", 0, "2dd"), "|c");
  const yank = setup("foo\nbar", 1);
  assert.deepEqual(press(yank.vim, yank.line, "yy"), [{ write: { text: "foo\n", linewise: true } }]);
  assert.equal(shown(yank.line), "f|oo\nbar");
});

test("text objects take words, quotes and brackets (VIM-03)", () => {
  assert.equal(after("foo bar baz", 5, "diw"), "foo | baz");
  assert.equal(after("foo bar baz", 5, "daw"), "foo |baz");
  assert.equal(after("foo bar", 3, "daw"), "fo|o", "on blanks: them and the word after");
  assert.equal(after("foo-bar baz", 1, "diW"), "| baz");
  assert.equal(after("a b c d", 0, "d3aw"), "|d");
  assert.equal(after('echo "hi there" x', 7, 'di"'), 'echo "|" x');
  assert.equal(after('echo "hi there" x', 7, 'da"'), "echo |x");
  assert.equal(after('echo "hi"', 0, 'ci"X<Esc>'), 'echo "|X"', "before the quotes, the first pair after");
  assert.equal(after("echo 'a b'", 6, "di'"), "echo '|'");
  assert.equal(after("echo `date`", 7, "di`"), "echo `|`");
  assert.equal(after("f(a, (b), c)", 6, "di("), "f(a, (|), c)");
  assert.equal(after("f(a, (b), c)", 6, "d2i("), "f(|)");
  assert.equal(after("f(a, (b), c)", 6, "da("), "f(a, |, c)");
  assert.equal(after("f(a, (b), c)", 6, "dib"), "f(a, (|), c)");
  assert.equal(after("x[1]", 1, "di["), "x[|]");
  assert.equal(after("x{1 2}", 3, "diB"), "x{|}");
  assert.equal(after("x{1 2}", 5, "di}"), "x{|}");
  assert.equal(after("<a b>", 2, "di<"), "<|>");
  assert.equal(after("foo bar", 5, 'di"'), "foo b|ar", "no quotes, nothing");
  const yank = setup("foo bar", 5);
  assert.deepEqual(press(yank.vim, yank.line, "yiw"), [{ write: { text: "bar", linewise: false } }]);
  assert.equal(shown(yank.line), "foo |bar");
});

test("x, X, s, S, C, D, r, R and ~ edit (VIM-03)", () => {
  assert.equal(after("abcdef", 1, "3x"), "a|ef");
  assert.equal(after("abcdef", 3, "2X"), "a|def");
  assert.equal(after("abc", 2, "x"), "a|b");
  assert.equal(after("abc", 1, "<Del>"), "a|c");
  assert.equal(after("abc", 0, "sX<Esc>"), "|Xbc");
  assert.equal(after("foo\nbar", 5, "SX<Esc>"), "foo\n|X");
  assert.equal(after("foo bar", 4, "CX<Esc>"), "foo |X");
  assert.equal(after("foo bar", 3, "D"), "fo|o");
  assert.equal(after("abc", 0, "rx"), "|xbc");
  assert.equal(after("abc", 0, "3rz"), "zz|z");
  assert.equal(after("abc", 0, "4rz"), "|abc", "too few characters: nothing");
  assert.equal(after("abcd", 1, "Rxy<Esc>"), "ax|yd");
  assert.equal(after("abcd", 1, "Rxyz<BS><Esc>"), "ax|yd", "Backspace puts back what was typed over");
  assert.equal(after("ab", 1, "Rxyz<Esc>"), "axy|z", "past the end it types on");
  assert.equal(after("abC", 0, "3~"), "AB|c");
  assert.equal(after("abC", 0, "~"), "A|bC");
});

test("i, a, I, A, o and O start Insert mode at their place", () => {
  assert.equal(after("abc", 1, "iX<Esc>"), "a|Xbc");
  assert.equal(after("abc", 1, "aX<Esc>"), "ab|Xc");
  assert.equal(after("  abc", 4, "IX<Esc>"), "  |Xabc");
  assert.equal(after("abc", 0, "AX<Esc>"), "abc|X");
  assert.equal(after("foo", 0, "obar<Esc>"), "foo\nba|r");
  assert.equal(after("foo", 0, "Obar<Esc>"), "ba|r\nfoo");
  assert.equal(after("", 0, "3ihi<Esc>"), "hihih|i", "a count repeats the insert");
});

test("put lays text after or before the cursor, lines below or above (VIM-07)", () => {
  const put = (text, cursor, register, options) => {
    const { line, vim } = setup(text, cursor);
    vim.put(line, register, options);
    return shown(line);
  };
  assert.equal(put("ab", 0, { text: "XY", linewise: false }), "aX|Yb");
  assert.equal(put("ab", 0, { text: "X", linewise: false }, { before: true }), "|Xab");
  assert.equal(put("ab", 0, { text: "X", linewise: false }, { count: 3 }), "aXX|Xb");
  assert.equal(put("", 0, { text: "X", linewise: false }), "|X");
  assert.equal(put("foo", 1, { text: "bar\n", linewise: true }), "foo\n|bar");
  assert.equal(put("foo", 1, { text: "  bar\n", linewise: true }, { before: true }), "  |bar\nfoo");
  assert.equal(put("foo", 1, null), "f|oo", "nothing kept, nothing put");
  assert.equal(put("a", 0, { text: "x\r\ny\x07", linewise: false }), "ax\n|y", "cleaned like a paste");

  const { line, vim } = setup("ab", 0);
  assert.deepEqual(press(vim, line, "p"), [{ put: { before: false, count: 1 } }]);
  assert.deepEqual(press(vim, line, "2P"), [{ put: { before: true, count: 2 } }]);
});

test("u undoes a whole change, an insert included, and ⌃R redoes it (VIM-03)", () => {
  const { line, vim } = setup("", 0, { mode: "insert" });
  press(vim, line, "hello world<Esc>");
  press(vim, line, "u");
  assert.equal(line.text, "");
  press(vim, line, "<C-r>");
  assert.equal(line.text, "hello world");
  press(vim, line, "bcwthere<Esc>");
  assert.equal(line.text, "hello there");
  press(vim, line, "u");
  assert.equal(line.text, "hello world", "cw and what it typed are one change");
  press(vim, line, "2u");
  assert.equal(line.text, "");
  press(vim, line, "2<C-r>");
  assert.equal(line.text, "hello there");
});

test(". repeats the last change, with a new count if given (VIM-03)", () => {
  assert.equal(after("a b c d", 0, "dw.."), "|d");
  assert.equal(after("a b c d e", 0, "dw2."), "|d e");
  assert.equal(after("foo", 0, "ix<Esc>."), "|xxfoo");
  assert.equal(after("foo bar", 0, "ciwX<Esc>w."), "X |X");
  assert.equal(after("abcdef", 0, "x."), "|cdef");
  assert.equal(after("a\nb\nc", 0, "dd."), "|c");
  assert.equal(after("abc", 0, "rxl."), "x|xc");
  assert.equal(after("foo", 0, "A!<Esc>."), "foo!|!");
  assert.equal(after("ab", 0, "~."), "A|B");
  assert.equal(after("ab", 0, "yl."), "|ab", "a yank is no change");
});

test("Visual mode selects characters or lines for an operator (VIM-02)", () => {
  const { line, vim } = setup("foo bar baz", 4);
  press(vim, line, "ve");
  assert.deepEqual(line.selected.range, [4, 7]);
  assert.equal(line.styles[5].bg, "selection");
  assert.deepEqual(press(vim, line, "y"), [{ write: { text: "bar", linewise: false } }]);
  assert.equal(vim.mode, "normal");
  assert.equal(line.selected, null);
  assert.equal(shown(line), "foo |bar baz");

  assert.equal(after("foo bar", 0, "vlld"), "| bar");
  assert.equal(after("abcdef", 1, "vllod"), "a|ef", "o swaps the ends");
  assert.equal(after("a\nb\nc", 2, "Vjd"), "|a");
  assert.equal(after("a\nb\nc", 2, "vX"), "a\n|c", "X takes whole lines");
  assert.equal(after("foo bar", 5, "viwd"), "foo| ");
  assert.equal(after("foo bar", 0, "vee~"), "|FOO BAR");
  assert.equal(after("foo bar", 0, "veU"), "|FOO bar");
  assert.equal(after("FOO", 0, "v$u"), "|foo");
  assert.equal(after("foo", 0, "v$rx"), "|xxx");
  assert.equal(after("foo bar", 0, "vecX<Esc>"), "|X bar");
  assert.equal(after("abcdef", 0, "vld."), "|ef", ". repeats over as many characters");
  assert.equal(after("abc", 0, "vv"), "|abc");
  assert.equal(after("abc", 0, "v<Esc>x"), "|bc");
  const lines = setup("one\ntwo", 0);
  press(lines.vim, lines.line, "V");
  assert.deepEqual(lines.line.selected.range, [0, 3]);
  assert.deepEqual(press(lines.vim, lines.line, "jy"), [{ write: { text: "one\ntwo\n", linewise: true } }]);
});

test("put in Visual mode takes the selection's place, keeping it instead", () => {
  const { line, vim } = setup("foo bar", 4);
  assert.deepEqual(press(vim, line, "viwp"), [{ put: { before: false, count: 1 } }]);
  assert.equal(vim.mode, "visual", "until the put arrives");
  const effects = vim.put(line, { text: "baz", linewise: false });
  assert.equal(shown(line), "foo ba|z");
  assert.deepEqual(effects, [{ write: { text: "bar", linewise: false } }]);
  assert.equal(vim.mode, "normal");
});

test("j and k move between lines, then through the history (VIM-06)", () => {
  const { line, vim } = setup("foo", 1);
  assert.deepEqual(press(vim, line, "k"), [{ step: -1 }]);
  assert.deepEqual(press(vim, line, "j"), [{ step: 1 }]);
  assert.deepEqual(press(vim, line, "<Up>"), [{ step: -1 }]);
  const lines = setup("ab\ncd", 1);
  assert.deepEqual(press(lines.vim, lines.line, "j"), []);
  assert.equal(shown(lines.line), "ab\nc|d", "keeping the column");
  assert.deepEqual(press(lines.vim, lines.line, "j"), [{ step: 1 }]);
  assert.deepEqual(press(lines.vim, lines.line, "k"), []);
  assert.deepEqual(press(lines.vim, lines.line, "j", { walking: true }), [{ step: 1 }], "a walk goes on");
  assert.equal(after("ab\ncd\nef", 7, "2k"), "a|b\ncd\nef");
});

test("/ and ? search the history, n and N step through it, Esc puts back the line (SCL-42)", () => {
  const { line, vim } = setup("git", 1);
  assert.deepEqual(press(vim, line, "/"), [{ search: true }]);
  assert.equal(vim.mode, "insert", "the query is typed");
  press(vim, line, "x");
  assert.equal(line.text, "gxit");
  assert.equal(vim.leaveSearch(line), true);
  assert.equal(vim.mode, "normal");
  assert.equal(vim.leaveSearch(line), false);
  assert.deepEqual(press(vim, line, "?"), [{ search: true }]);
  vim.leaveSearch(line);
  assert.deepEqual(press(vim, line, "n"), [{ history: -1 }]);
  assert.deepEqual(press(vim, line, "N"), [{ history: 1 }]);
  assert.deepEqual(press(vim, line, "<Esc>", { walking: true }), [{ cancel: true }]);
  assert.deepEqual(press(vim, line, "<CR>"), [{ run: true }]);
});

test("keys typed after one with effects come after them, in order", () => {
  const { line, vim } = setup("foo", 0);
  assert.deepEqual(vim.type("kx", line), [{ step: -1 }, { type: "x" }]);
  assert.equal(line.text, "foo", "x waits for the step");
  assert.deepEqual(vim.type("px", line), [{ put: { before: false, count: 1 } }, { type: "x" }]);
});

test("in Normal mode the suggestion shows from the last character; l, $ and w take it (VIM-08)", () => {
  const suggested = () => {
    const { line, vim } = setup("git ch", 5);
    line.suggest("git checkout main");
    return { line, vim };
  };
  const { line, vim } = suggested();
  assert.equal(line.suggestion, "eckout main");
  press(vim, line, "l");
  assert.equal(shown(line), "git checkout mai|n");
  for (const key of ["$", "<Right>"]) {
    const next = suggested();
    press(next.vim, next.line, key);
    assert.equal(next.line.text, "git checkout main", key);
  }
  const word = suggested();
  press(word.vim, word.line, "w");
  assert.equal(shown(word.line), "git checkou|t");
  const away = suggested();
  away.line.cursor = 0;
  assert.equal(away.line.suggestion, "", "only at the end");
  press(away.vim, away.line, "l");
  assert.equal(shown(away.line), "g|it ch");
});

test("a two-key escape goes to Normal mode from Insert mode (VIM-09)", () => {
  assert.equal(after("", 0, "foojk", { mode: "insert", escapeKeys: "jk" }), "fo|o");
  assert.equal(after("", 0, "jxk", { mode: "insert", escapeKeys: "jk" }), "jxk|");
  assert.equal(after("", 0, "foojk", { mode: "insert" }), "foojk|", "none set");
  const { line, vim } = setup("", 0, { mode: "insert", escapeKeys: "jk" });
  press(vim, line, "j");
  vim.takes(keyEvent({ key: "ArrowLeft", code: "ArrowLeft" }));
  press(vim, line, "k");
  assert.equal(line.text, "jk", "a key between ends it");
  for (const keys of ["j", "jkl", "j k", "\n "]) {
    const invalid = new Vim({ escapeKeys: keys });
    assert.equal(invalid.escapeKeys, null, JSON.stringify(keys));
  }
});

test("↩ from Normal mode runs; an unfinished command goes on in Insert mode", () => {
  const { line, vim } = setup("echo 'a", 2);
  assert.deepEqual(press(vim, line, "<CR>"), [{ run: true }]);
  vim.continueLine(line);
  assert.equal(vim.mode, "insert");
  assert.equal(shown(line), "echo 'a|");
});

test("keys of a command wait for the rest; Esc or a key that isn't one ends it", () => {
  assert.deepEqual(parse(["2", "d"]), { more: true, char: false });
  assert.deepEqual(parse(["f"]), { more: true, char: true });
  assert.deepEqual(parse(["d", "i"]), { more: true, char: false });
  assert.deepEqual(parse(["g"]), { more: true, char: false });
  assert.deepEqual(parse(["d", "z"]), { command: null });
  assert.deepEqual(parse(["1", "0", "w"]), { command: { motion: { key: "w" }, count: 10 } });
  assert.deepEqual(parse(["0"]), { command: { motion: { key: "0" }, count: 0 } });
  assert.equal(after("foo bar", 0, "d<Esc>w"), "foo |bar");
  assert.equal(after("foo bar", 0, "f<Left>l"), "f|oo bar", "a key that isn't a character ends f");
  assert.equal(after("foo bar", 0, "Qw"), "foo |bar", "an unknown key does nothing");
  assert.equal(after("a\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk", 0, "9999999j"), "a\nb\nc\nd\ne\nf\ng\nh\ni\nj\n|k");
});

test("the cursor rests on a character wherever it lands in Normal mode", () => {
  const { line, vim } = setup("abc\n\nde", 3);
  assert.equal(shown(line), "ab|c\n\nde");
  line.cursor = 4;
  vim.settle(line);
  assert.equal(shown(line), "abc\n|\nde", "an empty line holds it");
  line.cursor = 7;
  vim.settle(line);
  assert.equal(shown(line), "abc\n\nd|e");
});
