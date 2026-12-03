import assert from "node:assert/strict";
import { test } from "node:test";

import { CommandLine, cleanText, invisibleChars, keyAction, layoutCommandLine } from "../../src/js/command-line.js";
import { FLAG, cssColor } from "../../src/js/terminal-view.js";

const key = (name, mods = {}) => ({
  key: name,
  code: mods.code ?? (/^[a-z]$/.test(name) ? `Key${name.toUpperCase()}` : name),
  ctrlKey: Boolean(mods.ctrl),
  altKey: Boolean(mods.alt),
  shiftKey: Boolean(mods.shift),
  metaKey: Boolean(mods.cmd),
});

/** Applies edits by name, returning the text with `|` at the cursor. */
function edited(text, cursor, ...edits) {
  const line = new CommandLine(text, cursor);
  for (const edit of edits) line.edit(edit);
  return line.text.slice(0, line.cursor) + "|" + line.text.slice(line.cursor);
}

test("text goes in at the cursor, cleaned of control characters", () => {
  const line = new CommandLine("git main", 4);
  line.insert("checkout ");
  assert.equal(line.text, "git checkout main");
  assert.equal(line.cursor, 13);
  assert.deepEqual([line.before, line.after], ["git checkout ", "main"]);
  line.insert("\x1b[201~\x03x");
  assert.equal(line.before, "git checkout [201~x");
  assert.equal(cleanText("a\r\nb\rc\td\x7f\x9b"), "a\nb\nc\td");
});

test("the cursor moves and deletes whole characters as the user sees them", () => {
  assert.equal(edited("e\u0301t", 3, "left", "left"), "|e\u0301t");
  assert.equal(edited("👨‍👩‍👧 x", 0, "right"), "👨‍👩‍👧| x");
  assert.equal(edited("a👍🏽b", 5, "backspace"), "a|b");
  assert.equal(edited("a世b", 1, "delete"), "a|b");
  assert.equal(edited("ab", 0, "left", "backspace"), "|ab");
  assert.equal(edited("ab", 2, "right", "delete"), "ab|");
});

test("Home and End go to the ends of the cursor's line", () => {
  assert.equal(edited("for x\n  do y\ndone", 9, "home"), "for x\n|  do y\ndone");
  assert.equal(edited("for x\n  do y\ndone", 9, "end"), "for x\n  do y|\ndone");
  assert.equal(edited("ls -l", 2, "home", "end"), "ls -l|");
});

test("keys edit, run, or hand the line to the shell", () => {
  const mode = { appCursor: false, optionAsMeta: true };
  const action = (event, empty = false) => keyAction(event, mode, { empty });
  assert.deepEqual(action(key("ArrowLeft")), { edit: "left" });
  assert.deepEqual(action(key("Backspace")), { edit: "backspace" });
  assert.deepEqual(action(key("a", { ctrl: true })), { edit: "home" });
  assert.deepEqual(action(key("e", { ctrl: true })), { edit: "end" });
  assert.deepEqual(action(key("Enter")), { run: true });
  assert.deepEqual(action(key("l", { ctrl: true })), { key: "\x0c" });
  assert.deepEqual(action(key("d", { ctrl: true }), true), { pass: "\x04" });
  // Everything else goes to the shell's own line editor, encoded as for the terminal.
  assert.deepEqual(action(key("d", { ctrl: true })), { handOff: "\x04" });
  assert.deepEqual(action(key("c", { ctrl: true })), { handOff: "\x03" });
  assert.deepEqual(action(key("ArrowUp", { shift: true })), { handOff: "\x1b[1;2A" });
  assert.deepEqual(action(key("Escape")), { handOff: "\x1b" });
  assert.deepEqual(action(key("b", { alt: true, code: "KeyB" })), { handOff: "\x1bb" });
  assert.deepEqual(action(key("ArrowLeft", { alt: true })), { handOff: "\x1b[1;3D" });
  // Text arrives through the input element; ⌘ belongs to the menu.
  assert.equal(action(key("x")), null);
  assert.equal(action(key("v", { cmd: true })), null);
});

test("Tab, ⌃I and ⇧Tab complete here rather than in the shell (SCL-30)", () => {
  const action = (event) => keyAction(event, { optionAsMeta: true }, { empty: false });
  assert.deepEqual(action(key("Tab")), { complete: 1 });
  assert.deepEqual(action(key("i", { ctrl: true })), { complete: 1 });
  assert.deepEqual(action(key("Tab", { shift: true })), { complete: -1 });
  assert.deepEqual(action(key("Tab", { alt: true })), { handOff: "\x1b\t" });
  assert.equal(action(key("Tab", { cmd: true })), null);
});

test("↑, ↓, ⌃P, ⌃N and ⌃R go through the history here (SCL-41, SCL-42)", () => {
  const action = (event, walking = false) => keyAction(event, { appCursor: true }, { empty: false, walking });
  assert.deepEqual(action(key("ArrowUp")), { step: -1 });
  assert.deepEqual(action(key("ArrowDown")), { step: 1 });
  assert.deepEqual(action(key("p", { ctrl: true })), { step: -1 });
  assert.deepEqual(action(key("n", { ctrl: true })), { step: 1 });
  assert.deepEqual(action(key("r", { ctrl: true })), { search: true });
  // Esc puts the line back while walking through the history, else goes to the shell.
  assert.deepEqual(action(key("Escape"), true), { cancel: true });
  assert.deepEqual(action(key("Escape")), { handOff: "\x1b" });
  assert.equal(action(key("ArrowUp", { cmd: true })), null, "⌘↑ is the menu's");
});

test("up and down move between the lines of a command, keeping the column", () => {
  const text = "for x in a b\ndo\n  echo $x\ndone";
  assert.equal(edited(text, 9, "down"), "for x in a b\ndo|\n  echo $x\ndone");
  assert.equal(edited(text, 9, "down", "down"), "for x in a b\ndo\n  |echo $x\ndone");
  assert.equal(edited(text, 25, "up"), "for x in a b\ndo|\n  echo $x\ndone");
  assert.equal(edited(text, 4, "up"), "for |x in a b\ndo\n  echo $x\ndone", "the first line stays");
  assert.equal(edited(text, 31, "down"), "for x in a b\ndo\n  echo $x\ndone|", "the last line stays");
  // Columns count cells: a wide character takes two.
  assert.equal(edited("世界x\nabcde", 2, "down"), "世界x\nabcd|e");
  assert.equal(edited("世界x\nabcde", 8, "up"), "世界|x\nabcde");
  assert.equal(edited("世界x\nabcde", 9, "up"), "世界x|\nabcde", "past its end: the end");
  assert.equal(edited("世界x\nabcde", 7, "up"), "世|界x\nabcde", "inside a wide character: on it");

  const line = new CommandLine(text, 2);
  assert.deepEqual([line.onFirstLine, line.onLastLine], [true, false]);
  line.cursor = text.length;
  assert.deepEqual([line.onFirstLine, line.onLastLine], [false, true]);
  line.cursor = 13;
  assert.deepEqual([line.onFirstLine, line.onLastLine], [false, false]);
  assert.deepEqual([new CommandLine("ls").onFirstLine, new CommandLine("ls").onLastLine], [true, true]);
});

test("a match a history step found is marked while the text stays the same (SCL-41)", () => {
  // AT-08: `main`, then ↑, shows `git checkout main` with `main` marked.
  const line = new CommandLine("git checkout main");
  line.mark([13, 17]);
  const backgrounds = (line) => Array.from(line.styles, (style) => style?.bg ?? null);
  assert.deepEqual(backgrounds(line), [...Array(13).fill(null), ...Array(4).fill("match")]);
  assert.equal(cssColor(line.styles[13].bg), "var(--match)");
  // Highlighting keeps the mark and colours on top of it.
  line.highlight({ spans: [[0, 3, "command"], [13, 17, "string"]] }, line.text);
  assert.deepEqual(line.styles[14], { fg: "syntax-string", bg: "match", flags: 0 });
  line.insert("!");
  assert.ok(backgrounds(line).every((bg) => bg !== "match"), "gone once the text changes");
  line.mark([0, 3]);
  line.clear();
  assert.equal(line.marked, null);
});

test("a completion replaces the word and leaves the cursor after it (SCL-31)", () => {
  const line = new CommandLine("cat sr more", 6);
  line.replace(4, 6, "src/");
  assert.deepEqual([line.before, line.after], ["cat src/", " more"]);
  line.replace(4, 8, "'my file.txt' ");
  assert.equal(line.text, "cat 'my file.txt'  more");
  assert.equal(line.cursor, 18);
});

const run = (col, text, flags = 0) => [col, text, -1, -2, flags, -1];

test("the line is laid out from the prompt, packed into runs like the grid's", () => {
  assert.deepEqual(layoutCommandLine("ls -la", 6, 2, 80), {
    rows: [[run(2, "ls -la")]],
    cursor: [0, 8],
    height: 1,
  });
  // Wide characters and characters with marks are runs of their own.
  assert.deepEqual(layoutCommandLine("a世e\u0301b", 1, 0, 80).rows, [
    [run(0, "a"), run(1, "世", FLAG.WIDE), run(3, "e\u0301"), run(4, "b")],
  ]);
  assert.deepEqual(layoutCommandLine("a世e\u0301b", 1, 0, 80).cursor, [0, 1]);
  assert.deepEqual(layoutCommandLine("a世e\u0301b", 2, 0, 80).cursor, [0, 3]);
  assert.deepEqual(layoutCommandLine("a世e\u0301b", 5, 0, 80).cursor, [0, 5]);
});

test("long lines wrap, newlines start at column 0, and tabs reach the next stop", () => {
  const wrapped = layoutCommandLine("abcdefgh", 8, 5, 10);
  assert.deepEqual(wrapped.rows, [[run(5, "abcde")], [run(0, "fgh")]]);
  assert.deepEqual(wrapped.cursor, [1, 3]);

  // A line ending exactly at the edge puts the cursor on the next row.
  const full = layoutCommandLine("abcde", 5, 5, 10);
  assert.deepEqual(full.cursor, [1, 0]);
  assert.equal(full.height, 2);

  // A wide character that doesn't fit in the last column moves down.
  assert.deepEqual(layoutCommandLine("abcd世", 5, 5, 10).rows, [[run(5, "abcd")], [run(0, "世", FLAG.WIDE)]]);

  const lines = layoutCommandLine("for x\n  do\ndone", 9, 4, 80);
  assert.deepEqual(lines.rows, [[run(4, "for x")], [run(0, "  do")], [run(0, "done")]]);
  assert.deepEqual(lines.cursor, [1, 3]);

  assert.deepEqual(layoutCommandLine("a\tb", 3, 2, 80).rows, [[run(2, "a     b")]]);
});

/** A line with `text` typed and `command` suggested for it. */
function suggesting(text, command, cursor = text.length) {
  const line = new CommandLine(text, cursor);
  line.suggest(command);
  return line;
}

test("a suggestion shows after the cursor while the line begins it", () => {
  assert.equal(suggesting("git ch", "git checkout main").suggestion, "eckout main");
  // Typing what it suggests keeps it; anything else hides it (SCL-12).
  const line = suggesting("git ch", "git checkout main");
  line.insert("e");
  assert.equal(line.suggestion, "ckout main");
  line.insert("x");
  assert.equal(line.suggestion, "");
  line.edit("backspace");
  assert.equal(line.suggestion, "ckout main", "back again");
  // Only at the end of the line, and only for a longer command.
  assert.equal(suggesting("git ch", "git checkout main", 3).suggestion, "");
  assert.equal(suggesting("ls", "ls").suggestion, "");
  assert.equal(suggesting("", "ls").suggestion, "");
  assert.equal(suggesting("ls", null).suggestion, "");
  // A new prompt starts without one.
  line.clear();
  assert.equal(line.suggested, "");
});

test("→, ⌃F and End take the whole suggestion, without running it", () => {
  for (const edit of ["right", "end"]) {
    const line = suggesting("git ch", "git checkout main");
    line.edit(edit);
    assert.deepEqual([line.text, line.cursor, line.suggestion], ["git checkout main", 17, ""]);
  }
  // With none showing, they move as ever.
  assert.equal(edited("ls -l", 2, "right"), "ls |-l");
  const moved = suggesting("ls -l", "ls -la", 2);
  moved.edit("end");
  assert.deepEqual([moved.text, moved.suggestion], ["ls -l", "a"], "at the end, it shows again");

  const mode = { optionAsMeta: true };
  const line = suggesting("git ch", "git checkout main");
  assert.deepEqual(keyAction(key("ArrowRight"), mode, line), { edit: "right" });
  assert.deepEqual(keyAction(key("f", { ctrl: true }), mode, line), { edit: "right" });
  assert.deepEqual(keyAction(key("End"), mode, line), { edit: "end" });
  assert.deepEqual(keyAction(key("Enter"), mode, line), { run: true });
});

test("⌥→ takes the suggestion a word at a time", () => {
  const line = suggesting("git ch", "git checkout main -- src/js/main.js");
  const taken = [];
  while (line.suggestion) {
    const before = line.text;
    line.edit("acceptWord");
    taken.push(line.text.slice(before.length));
  }
  assert.deepEqual(taken, ["eckout", " main", " --", " src/", "js/", "main.js"]);
  assert.equal(line.cursor, line.text.length);
  const root = suggesting("cd", "cd /usr");
  root.edit("acceptWord");
  assert.equal(root.text, "cd /");

  // ⌥→ is the key, Option as Meta or not; with nothing suggested it goes to the shell as ever.
  const event = key("ArrowRight", { alt: true });
  for (const optionAsMeta of [true, false]) {
    assert.deepEqual(keyAction(event, { optionAsMeta }, suggesting("git ch", "git checkout")), {
      edit: "acceptWord",
    });
    assert.deepEqual(keyAction(event, { optionAsMeta }, suggesting("git ch", null)), { handOff: "\x1b[1;3C" });
  }
});

const suggested = (col, text, flags = 0) => run(col, text, flags | FLAG.SUGGESTION);

test("the suggestion is laid out after the text, in runs of its own", () => {
  const layout = layoutCommandLine("git ch", 6, 2, 80, "eckout main");
  assert.deepEqual(layout.rows, [[run(2, "git ch"), suggested(8, "eckout main")]]);
  assert.deepEqual(layout.cursor, [0, 8]);
  assert.equal(layout.height, 1);

  // It wraps and keeps its lines, but its rows are not the text's: nothing moves for them.
  const long = layoutCommandLine("for", 3, 5, 10, " x in a\ndo b\ndone");
  assert.deepEqual(long.rows, [
    [run(5, "for"), suggested(8, " x")],
    [suggested(0, " in a")],
    [suggested(0, "do b")],
    [suggested(0, "done")],
  ]);
  assert.equal(long.height, 1);
  // Only as many rows as the view has left.
  assert.equal(layoutCommandLine("for", 3, 5, 10, " x in a\ndo b\ndone", 2).rows.length, 2);
  assert.equal(layoutCommandLine("for", 3, 5, 10, " x in a\ndo b\ndone", 1).rows.length, 1);
  // A mark never joins across into it.
  assert.deepEqual(layoutCommandLine("e", 1, 0, 80, "\u0301").rows, [[run(0, "e"), suggested(1, "\u0301")]]);
});

/** A line with `text` typed and highlighted as `highlight` says, for `forText` if not `text`. */
function highlighted(text, highlight, forText = text, cursor = text.length) {
  const line = new CommandLine(text, cursor);
  line.highlight(highlight, forText);
  return line;
}

/** The colour of each character of `line`, or "" for the default. */
const colours = (line) => Array.from(line.text, (_, i) => line.styles[i]?.fg ?? "");

test("the highlighting colours the line by token (SCL-20)", () => {
  // AT-06: `gti` shows in the error colour.
  const line = highlighted("gti status", { spans: [[0, 3, "unknown"]] });
  const layout = layoutCommandLine(line.text, line.cursor, 2, 80, "", Infinity, line.styles);
  assert.deepEqual(layout.rows, [[[2, "gti", "syntax-error", -2, 0, -1], run(5, " status")]]);

  const styles = highlighted('ls -l "a" > x # c', {
    spans: [
      [0, 2, "command"],
      [3, 5, "option"],
      [6, 9, "string"],
      [10, 11, "operator"],
      [14, 17, "comment"],
    ],
  }).styles;
  assert.deepEqual(
    [0, 3, 6, 10, 14].map((i) => styles[i].fg),
    ["syntax-command", "syntax-option", "syntax-string", "syntax-operator", "syntax-comment"],
  );
  // Errors are underlined too, so they don't rely on colour alone; paths are underlined (SCL-22).
  const marked = highlighted("cat 'a file", { spans: [[4, 5, "error"]], paths: [[0, 3]] }).styles;
  assert.equal(marked[4].fg, "syntax-error");
  assert.equal(marked[4].flags, FLAG.CURLY_UNDERLINE);
  assert.equal(marked[0].flags, FLAG.UNDERLINE);
  assert.equal(cssColor("syntax-error"), "var(--syntax-error)");
});

test("the last highlighting carries over to text typed since", () => {
  // Typed on at the end: a string grows, but an error and an unknown command don't.
  const string = highlighted('echo "abc', { spans: [[0, 4, "keyword"], [5, 6, "error"], [6, 8, "string"]] }, 'echo "ab');
  assert.deepEqual(colours(string).slice(5), ["syntax-error", "syntax-string", "syntax-string", "syntax-string"]);
  const command = highlighted("git", { spans: [[0, 2, "unknown"]] }, "gi");
  assert.deepEqual(colours(command), ["syntax-error", "syntax-error", ""]);
  // Text after an edit moves with it; text an edit replaced loses its colour.
  const moved = highlighted("x ls -l", { spans: [[0, 2, "command"], [3, 5, "option"]] }, "ls -l");
  assert.deepEqual(colours(moved), ["", "", "syntax-command", "syntax-command", "", "syntax-option", "syntax-option"]);
  const replaced = highlighted("ls -x", { spans: [[0, 2, "command"], [3, 5, "option"]], paths: [[3, 5]] }, "ls ab");
  assert.deepEqual(colours(replaced), ["syntax-command", "syntax-command", "", "", ""]);
  // Paths are known only for what was asked about.
  const path = highlighted("cat READMEx", { paths: [[4, 10]] }, "cat README");
  assert.equal(path.styles[10], undefined);
  // A new prompt starts without any.
  path.clear();
  assert.equal(path.highlighting, null);
});

test("the bracket or quote by the cursor lights up with its partner (SCL-23)", () => {
  const pairs = [[6, 7, 8, 9], [5, 6, 9, 10]];
  const backgrounds = (line) => Array.from(line.text, (_, i) => (line.styles[i]?.bg === "match-focused" ? "^" : " ")).join("");
  // On the `(`, or just after the closing `"`.
  assert.equal(backgrounds(highlighted('echo "(a)"', { pairs }, 'echo "(a)"', 6)), "      ^ ^ ");
  assert.equal(backgrounds(highlighted('echo "(a)"', { pairs }, 'echo "(a)"', 10)), '     ^   ^');
  assert.equal(backgrounds(highlighted('echo "(a)"', { pairs }, 'echo "(a)"', 2)), "          ");
  // Only while the highlighting is of the text as it stands.
  assert.equal(backgrounds(highlighted('echo "(a)" ', { pairs }, 'echo "(a)"', 6)), "           ");
});

test("invisible and look-alike characters are marked (SCL-24)", () => {
  assert.deepEqual(invisibleChars("ls\u00a0-l"), [[2, 1]]);
  assert.deepEqual(invisibleChars("a\u200bb\ufeff \u2003"), [[1, 1], [3, 1], [5, 1]]);
  assert.deepEqual(invisibleChars("echo \u201chi\u201d \u2013v"), [[5, 1], [8, 1], [10, 1]]);
  // Joiners inside an emoji belong to it; text in other scripts is no look-alike.
  assert.deepEqual(invisibleChars("👨‍👩‍👧 héllo 世界 ❤️"), []);
  assert.deepEqual(invisibleChars("a\u200db"), [[1, 1]]);

  // A zero-width one takes a cell of its own, so the mark shows; the cursor counts it.
  const line = new CommandLine("a\u200bb");
  const layout = layoutCommandLine(line.text, line.cursor, 0, 80, "", Infinity, line.styles);
  assert.deepEqual(layout.rows, [[run(0, "a"), run(1, "\u200b", FLAG.INVISIBLE), run(2, "b")]]);
  assert.deepEqual(layout.cursor, [0, 3]);
  const nbsp = new CommandLine("ls\u00a0-l");
  assert.deepEqual(layoutCommandLine(nbsp.text, 0, 0, 80, "", Infinity, nbsp.styles).rows, [
    [run(0, "ls"), run(2, "\u00a0", FLAG.INVISIBLE), run(3, "-l")],
  ]);

  // ⌥Space types a plain space, not the no-break space macOS gives it, Option as Meta or not. It
  // expands an abbreviation as Space does, unless ⇧ is down too (SCL-51).
  for (const optionAsMeta of [true, false]) {
    for (const shift of [false, true]) {
      const event = key(" ", { alt: true, shift, code: "Space" });
      const expected = shift ? { insert: " " } : { insert: " ", expand: true };
      assert.deepEqual(keyAction(event, { optionAsMeta }, { empty: false }), expected);
    }
  }
});

test("Space may expand an abbreviation, ⇧Space never does (SCL-50, SCL-51)", () => {
  const mode = { optionAsMeta: true };
  assert.deepEqual(keyAction(key(" ", { code: "Space" }), mode, { empty: false }), { insert: " ", expand: true });
  assert.deepEqual(keyAction(key(" ", { code: "Space", shift: true }), mode, { empty: true }), { insert: " " });
  // ⌃Space is still the shell's, and ⌘Space the system's.
  assert.deepEqual(keyAction(key(" ", { code: "Space", ctrl: true }), mode, { empty: false }), { handOff: "\x00" });
  assert.equal(keyAction(key(" ", { code: "Space", cmd: true }), mode, { empty: false }), null);
});

/** Types `text` a character at a time, as keys arrive. */
function type(line, text) {
  for (const char of text) line.insert(char);
}

test("an expansion goes on the line as one step that undo takes back (AT-09)", () => {
  const line = new CommandLine();
  type(line, "gco ");
  const asked = line.awaitExpansion(3);
  assert.deepEqual(line.pendingEnds, [3]);
  assert.equal(line.settle(asked, { start: 0, end: 3, text: "git checkout" }), true);
  assert.equal(line.text, "git checkout ");
  assert.equal(line.cursor, 13);
  assert.deepEqual(line.pendingEnds, []);

  // ⌘Z brings back the abbreviation as typed, space and all; ⇧⌘Z expands it again.
  assert.equal(line.undo(), true);
  assert.deepEqual([line.text, line.cursor], ["gco ", 4]);
  assert.equal(line.redo(), true);
  assert.deepEqual([line.text, line.cursor], ["git checkout ", 13]);
  assert.equal(line.redo(), false);
});

test("an expansion keeps what was typed after it, and the cursor there", () => {
  const line = new CommandLine();
  type(line, "gco ma");
  line.expand(0, 3, "git checkout");
  assert.deepEqual([line.text, line.cursor], ["git checkout ma", 15]);
  const before = new CommandLine("ls; gco main", 1);
  before.expand(4, 7, "git checkout");
  assert.equal(before.cursor, 1, "a cursor before the word stays");
  const inside = new CommandLine("gco main", 2);
  inside.expand(0, 3, "git checkout");
  assert.equal(inside.cursor, 12, "a cursor inside the word goes after its expansion");
});

test("an answer goes on the line only while it still starts as it did", () => {
  // The space was deleted before the answer came.
  const deleted = new CommandLine();
  type(deleted, "gco ");
  const asked = deleted.awaitExpansion(3);
  deleted.edit("backspace");
  assert.deepEqual(deleted.pendingEnds, [], "↩ won't expand it either");
  assert.equal(deleted.settle(asked, { start: 0, end: 3, text: "git checkout" }), false);
  assert.equal(deleted.text, "gco");

  // Typed on meanwhile: still expands. Asked twice about one word: the second answer is moot.
  const line = new CommandLine();
  type(line, "gco ");
  const first = line.awaitExpansion(3);
  line.edit("backspace");
  type(line, " ");
  const second = line.awaitExpansion(3);
  type(line, "m");
  assert.deepEqual(line.pendingEnds, [3, 3]);
  assert.equal(line.settle(second, { start: 0, end: 3, text: "git checkout" }), true);
  assert.equal(line.text, "git checkout m");
  assert.deepEqual(line.pendingEnds, [], "the stale end can't expand `git` on ↩");
  assert.equal(line.settle(first, { start: 0, end: 3, text: "git checkout" }), false);
  assert.equal(line.text, "git checkout m");

  // No expansion, or a new prompt: nothing changes, nothing is left waiting.
  const none = new CommandLine();
  type(none, "ls ");
  assert.equal(none.settle(none.awaitExpansion(2), null), false);
  assert.deepEqual(none.pendingEnds, []);
  const cleared = new CommandLine();
  type(cleared, "gco ");
  const gone = cleared.awaitExpansion(3);
  cleared.clear();
  assert.equal(cleared.settle(gone, { start: 0, end: 3, text: "git checkout" }), false);
});

test("undo takes back typing a word at a time, and deleting a run at a time (SCL-60)", () => {
  const line = new CommandLine();
  type(line, "git checkout main");
  const undone = [];
  while (line.undo()) undone.push(line.text);
  assert.deepEqual(undone, ["git checkout", "git", ""]);
  const redone = [];
  while (line.redo()) redone.push(line.text);
  assert.deepEqual(redone, ["git", "git checkout", "git checkout main"]);

  // Keys that arrive together still type; a paste is a step of its own.
  const pasted = new CommandLine();
  pasted.insert("ec");
  pasted.insert("ho");
  pasted.insert(" a b", { paste: true });
  pasted.undo();
  assert.equal(pasted.text, "echo");
  pasted.undo();
  assert.equal(pasted.text, "");

  // Deleting joins deleting; a move ends the step.
  const deleting = new CommandLine("one two");
  deleting.edit("backspace");
  deleting.edit("backspace");
  deleting.edit("left");
  deleting.edit("backspace");
  assert.equal(deleting.text, "onet");
  deleting.undo();
  assert.equal(deleting.text, "one t");
  deleting.undo();
  assert.deepEqual([deleting.text, deleting.cursor], ["one two", 7]);
});

test("undo takes back a suggestion taken, a completion and a walk through the history", () => {
  const line = new CommandLine();
  type(line, "git ch");
  line.suggest("git checkout main");
  line.edit("end");
  assert.equal(line.text, "git checkout main");
  line.undo();
  assert.equal(line.text, "git ch");
  line.replace(4, 6, "checkout ");
  line.undo();
  assert.equal(line.text, "git ch");

  // However far a walk goes, it is one step; one that ends as typed leaves none.
  const walked = new CommandLine();
  type(walked, "ma");
  walked.replace(0, 2, "make", "walk");
  walked.replace(0, 4, "make test", "walk");
  walked.undo();
  assert.equal(walked.text, "ma");
  const restored = new CommandLine();
  type(restored, "ma");
  restored.replace(0, 2, "make", "walk");
  restored.replace(0, 4, "ma", "walk");
  assert.equal(restored.undo(), true);
  assert.equal(restored.text, "", "the step before the walk, not the line as it already is");

  // A new prompt forgets them all; a new change forgets what was undone.
  line.clear();
  assert.equal(line.undo(), false);
  type(line, "a b");
  line.undo();
  type(line, "c");
  assert.equal(line.redo(), false);
});
