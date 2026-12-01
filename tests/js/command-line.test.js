import assert from "node:assert/strict";
import { test } from "node:test";

import { CommandLine, cleanText, keyAction, layoutCommandLine } from "../../src/js/command-line.js";
import { FLAG } from "../../src/js/terminal-view.js";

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
  assert.deepEqual(action(key("Tab")), { handOff: "\t" });
  assert.deepEqual(action(key("ArrowUp")), { handOff: "\x1b[A" });
  assert.deepEqual(keyAction(key("ArrowUp"), { appCursor: true }, { empty: false }), { handOff: "\x1bOA" });
  assert.deepEqual(action(key("b", { alt: true, code: "KeyB" })), { handOff: "\x1bb" });
  assert.deepEqual(action(key("ArrowLeft", { alt: true })), { handOff: "\x1b[1;3D" });
  // Text arrives through the input element; ⌘ belongs to the menu.
  assert.equal(action(key("x")), null);
  assert.equal(action(key("v", { cmd: true })), null);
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
