import assert from "node:assert/strict";
import { test } from "node:test";

import { CopyKeys, parseCopy } from "../../src/js/copy-mode.js";

// Keys that aren't text, as the tests write them.
const NAMED = {
  "<Esc>": { key: "Escape", code: "Escape" },
  "<CR>": { key: "Enter", code: "Enter" },
  "<BS>": { key: "Backspace", code: "Backspace" },
  "<Left>": { key: "ArrowLeft", code: "ArrowLeft" },
  "<Right>": { key: "ArrowRight", code: "ArrowRight" },
  "<Up>": { key: "ArrowUp", code: "ArrowUp" },
  "<Down>": { key: "ArrowDown", code: "ArrowDown" },
  "<Home>": { key: "Home", code: "Home" },
  "<End>": { key: "End", code: "End" },
  "<PageUp>": { key: "PageUp", code: "PageUp" },
  "<Tab>": { key: "Tab", code: "Tab" },
  "<C-[>": { key: "[", code: "BracketLeft", ctrlKey: true },
  "<C-c>": { key: "c", code: "KeyC", ctrlKey: true },
  "<C-u>": { key: "u", code: "KeyU", ctrlKey: true },
  "<C-d>": { key: "d", code: "KeyD", ctrlKey: true },
  "<C-b>": { key: "b", code: "KeyB", ctrlKey: true },
  "<C-f>": { key: "f", code: "KeyF", ctrlKey: true },
  "<C-v>": { key: "v", code: "KeyV", ctrlKey: true },
  "<M-b>": { key: "b", code: "KeyB", altKey: true },
};

const keyEvent = (event) => ({ ctrlKey: false, altKey: false, shiftKey: false, metaKey: false, ...event });

/**
 * Sends `keys` as main.js does: named keys as key presses, everything else as typed text. Returns
 * the commands sent and whether copy mode was left.
 */
function press(copy, keys, context = { optionAsMeta: true }) {
  const commands = [];
  let leave = false;
  for (const token of keys.match(/<[^>]+>|[^<]+|</g) ?? []) {
    let result;
    if (NAMED[token]) {
      const event = keyEvent(NAMED[token]);
      if (copy.takes(event, context) !== "copy") continue;
      result = copy.keydown(event);
    } else {
      result = copy.type(token);
    }
    commands.push(...result.commands);
    leave ||= result.leave;
  }
  return { commands, leave };
}

const move = (type, count = 0, more = {}) => ({ type: "move", motion: { type, ...more }, count });

test("motions, with counts, become move commands", () => {
  const copy = new CopyKeys();
  assert.deepEqual(press(copy, "hjkl3w").commands, [
    move("left"),
    move("down"),
    move("up"),
    move("right"),
    move("word", 3, { big: false }),
  ]);
  assert.deepEqual(press(copy, "0^$2EB").commands, [
    move("lineStart"),
    move("firstNonBlank"),
    move("lineEnd"),
    move("end", 2, { big: true }),
    move("back", 0, { big: true }),
  ]);
  assert.deepEqual(press(copy, "ggG12G%50%HML").commands, [
    move("top"),
    move("bottom"),
    move("bottom", 12),
    move("bracket"),
    move("bracket", 50),
    move("screenTop"),
    move("screenMiddle"),
    move("screenBottom"),
  ]);
  assert.deepEqual(press(copy, "10j").commands, [move("down", 10)], "0 after a count is a digit");
  assert.deepEqual(press(copy, "9999k").commands, [move("up", 999)], "counts are capped");
});

test("keys that aren't characters move as Vim's do", () => {
  const copy = new CopyKeys();
  assert.deepEqual(press(copy, "<Left><Right><Up><Down><Home><End><BS> ").commands, [
    move("left"),
    move("right"),
    move("up"),
    move("down"),
    move("lineStart"),
    move("lineEnd"),
    move("left"),
    move("right"),
  ]);
  assert.deepEqual(press(copy, "2<Home>").commands, [move("lineStart", 2)], "Home is no digit after a count");
});

test("f, t and the rest find a character on the line, and ; and , repeat", () => {
  const copy = new CopyKeys();
  assert.deepEqual(press(copy, "fx2tyF(T)").commands, [
    move("find", 0, { target: "x", back: false, till: false }),
    move("find", 2, { target: "y", back: false, till: true }),
    move("find", 0, { target: "(", back: true, till: false }),
    move("find", 0, { target: ")", back: true, till: true }),
  ]);
  assert.deepEqual(press(copy, ";,").commands, [
    move("repeatFind", 0, { reverse: false }),
    move("repeatFind", 0, { reverse: true }),
  ]);
  assert.deepEqual(press(copy, "fé").commands, [move("find", 0, { target: "é", back: false, till: false })]);
  assert.deepEqual(press(copy, "f<Esc>j").commands, [move("down")], "Esc drops a command begun");
  assert.equal(copy.pending, "");
});

test("[[ and ]] go to prompts, and gx opens what is under the cursor", () => {
  const copy = new CopyKeys();
  assert.deepEqual(press(copy, "[[2]]").commands, [move("promptBack"), move("promptForward", 2)]);
  assert.deepEqual(press(copy, "gx<CR>").commands, [
    { type: "open", confirm: false },
    { type: "open", confirm: true },
  ]);
  press(copy, "g");
  assert.equal(copy.pending, "g", "waits for the second key");
  assert.deepEqual(press(copy, "q").commands, [], "an unknown pair does nothing");
});

test("pages scroll with ⌃U, ⌃D, ⌃B and ⌃F", () => {
  const copy = new CopyKeys();
  const scroll = (page, count = 0) => ({ type: "scroll", page, count });
  assert.deepEqual(press(copy, "<C-u><C-d>5<C-b><C-f><PageUp>").commands, [
    scroll("halfUp"),
    scroll("halfDown"),
    scroll("up", 5),
    scroll("down"),
    scroll("up"),
  ]);
});

test("v, V and ⌃V select, the same key again stops, and y copies the selection", () => {
  const copy = new CopyKeys();
  const visual = (kind) => ({ type: "visual", kind });
  assert.deepEqual(press(copy, "vVv").commands, [visual("chars"), visual("line"), visual("chars")]);
  assert.equal(copy.visual, "chars");
  press(copy, "v");
  assert.equal(copy.visual, null);
  const { commands, leave } = press(copy, "<C-v>jly");
  assert.deepEqual(commands, [
    visual("block"),
    move("down"),
    move("right"),
    { type: "yank", motion: null, count: 0 },
  ]);
  assert.ok(leave, "y leaves copy mode");
  assert.equal(copy.visual, null);
});

test("y with a motion copies what it moves over; yy and Y copy lines", () => {
  const yank = (motion, count = 0) => ({ type: "yank", motion, count });
  const keys = (text) => {
    const result = press(new CopyKeys(), text);
    assert.ok(result.leave);
    return result.commands;
  };
  assert.deepEqual(keys("yw"), [yank({ type: "word", big: false })]);
  assert.deepEqual(keys("2y3e"), [yank({ type: "end", big: false }, 6)]);
  assert.deepEqual(keys("y$"), [yank({ type: "lineEnd" })]);
  assert.deepEqual(keys("yt)"), [yank({ type: "find", target: ")", back: false, till: true })]);
  assert.deepEqual(keys("y[["), [yank({ type: "promptBack" })]);
  assert.deepEqual(keys("3yy"), [yank({ type: "line" }, 3)]);
  assert.deepEqual(keys("Y"), [yank({ type: "line" })]);
  assert.deepEqual(keys("yj"), [yank({ type: "down" })]);
  assert.deepEqual(keys("yjk"), [yank({ type: "down" })], "keys after y go elsewhere");
  const copy = new CopyKeys();
  assert.deepEqual(press(copy, "y<Esc>"), { commands: [], leave: false }, "Esc drops y");
  assert.deepEqual(press(copy, "yq"), { commands: [], leave: false }, "y with no motion does nothing");
});

test("Esc, ⌃[, ⌃C and q leave copy mode, even from a selection", () => {
  for (const key of ["<Esc>", "<C-[>", "<C-c>", "q"]) {
    const copy = new CopyKeys();
    const { commands, leave } = press(copy, `v${key}`);
    assert.deepEqual(commands, [{ type: "visual", kind: "chars" }, { type: "leave" }], key);
    assert.ok(leave);
  }
  const copy = new CopyKeys();
  assert.deepEqual(press(copy, "2<Esc>"), { commands: [], leave: false }, "a count is dropped first");
});

test("/ and ? read a pattern, then search for it", () => {
  const copy = new CopyKeys();
  press(copy, "/err");
  assert.equal(copy.prompt, "/err");
  press(copy, "<BS>x");
  assert.equal(copy.prompt, "/erx");
  assert.deepEqual(press(copy, "<C-u>error: <CR>").commands, [
    { type: "search", pattern: "error: ", backward: false, count: 0 },
  ]);
  assert.equal(copy.prompt, null);
  assert.deepEqual(press(copy, "2?(a|b)q<CR>nN").commands, [
    { type: "search", pattern: "(a|b)q", backward: true, count: 2 },
    move("searchNext", 0, { reverse: false }),
    move("searchNext", 0, { reverse: true }),
  ]);
  assert.deepEqual(press(copy, "/<CR>").commands, [{ type: "search", pattern: "", backward: false, count: 0 }]);
  // Esc, or ⌫ on nothing, cancels the search and stays in copy mode.
  assert.deepEqual(press(copy, "/ab<Esc>"), { commands: [], leave: false });
  assert.deepEqual(press(copy, "?a<BS><BS>j").commands, [move("down")]);
  // A paste goes into the pattern, on one line, and nowhere otherwise.
  press(copy, "/");
  copy.paste("one\ntwo");
  assert.equal(copy.prompt, "/one two");
  press(copy, "<Esc>");
  assert.deepEqual(copy.paste("ignored"), { commands: [], leave: false });
  assert.equal(copy.prompt, null);
});

test("characters arrive as text; other keys are copy mode's, and ⌘ is the menu's", () => {
  const copy = new CopyKeys();
  assert.equal(copy.takes(keyEvent({ key: "j", code: "KeyJ" })), "text");
  assert.equal(copy.takes(keyEvent({ key: "G", code: "KeyG", shiftKey: true })), "text");
  assert.equal(copy.takes(keyEvent({ key: "ø", code: "KeyO", altKey: true })), "text", "Option as a character");
  assert.equal(copy.takes(keyEvent({ key: "b", code: "KeyB", altKey: true }), { optionAsMeta: true }), "copy");
  assert.equal(copy.takes(keyEvent(NAMED["<Esc>"])), "copy");
  assert.equal(copy.takes(keyEvent(NAMED["<C-v>"])), "copy");
  assert.equal(copy.takes(keyEvent({ key: "C", code: "KeyC", metaKey: true, shiftKey: true })), null);
  assert.equal(copy.takes(keyEvent({ key: "Shift", code: "ShiftLeft", shiftKey: true })), null);
  // Keys copy mode has no use for are swallowed, so none reaches the program.
  assert.deepEqual(press(copy, "<Tab><M-b>zZ"), { commands: [], leave: false });
});

test("AT-13: ?error ↩ V y copies the line found and leaves", () => {
  const copy = new CopyKeys();
  const { commands, leave } = press(copy, "?error<CR>Vy");
  assert.deepEqual(commands, [
    { type: "search", pattern: "error", backward: true, count: 0 },
    { type: "visual", kind: "line" },
    { type: "yank", motion: null, count: 0 },
  ]);
  assert.ok(leave);
});

test("parseCopy waits for the keys a command still needs", () => {
  assert.deepEqual(parseCopy(["2"]), { more: true, char: false });
  assert.deepEqual(parseCopy(["f"]), { more: true, char: true });
  assert.deepEqual(parseCopy(["y", "2"]), { more: true, char: false });
  assert.deepEqual(parseCopy(["y", "t"]), { more: true, char: true });
  assert.deepEqual(parseCopy(["["]), { more: true, char: false });
  assert.deepEqual(parseCopy(["/"]), { search: { backward: false, count: 0 } });
  assert.deepEqual(parseCopy(["y"], true), { command: { type: "yank", motion: null, count: 0 } });
  assert.deepEqual(parseCopy(["Y"], true), { command: { type: "yank", motion: null, count: 0 } });
});
