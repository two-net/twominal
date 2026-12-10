import assert from "node:assert/strict";
import { test } from "node:test";

import { createActionRouter, tabIndexFor } from "../../src/js/actions.js";
import { runCells } from "../../src/js/cells.js";
import { pasteQuestion, runningMessage, sheetGroups, shellOptions } from "../../src/js/dialogs.js";
import { fieldKeyAction, statusText } from "../../src/js/find-bar.js";
import { clampFontSize, FONT_SIZE, zoomedFontSize } from "../../src/js/fonts.js";
import { indicatorItems } from "../../src/js/indicators.js";
import {
  cssColor,
  cursorScales,
  exitMessage,
  failureReason,
  failureTitle,
  glide,
  nextFocus,
  rowText,
  spanRects,
} from "../../src/js/terminal-view.js";

test("indicators appear only for reported states", () => {
  assert.deepEqual(indicatorItems({ vimMode: null, private: false, scl: null }), []);
  assert.deepEqual(
    indicatorItems({ vimMode: "normal", private: true, scl: "unavailable" }).map((item) => item.label),
    ["Normal", "Private", "Plain terminal"],
  );
  assert.deepEqual(indicatorItems({ scl: "on" }), [], "an active smart command line needs no indicator");
});

test("copy mode shows its selection, and the search being typed or the session's note", () => {
  const labels = (state) => indicatorItems(state).map((item) => `${item.key}:${item.label}`);
  const copy = (more = {}) => ({ visual: null, prompt: null, message: null, ...more });
  assert.deepEqual(labels({ copy: copy(), vimMode: "insert", private: true }), ["copy:Copy", "private:Private"]);
  assert.deepEqual(labels({ copy: copy({ visual: "line" }) }), ["copy:Visual Line"]);
  assert.deepEqual(labels({ copy: copy({ visual: "block", prompt: "/Err" }) }), ["copy:Visual Block", "copy-text:/Err"]);
  assert.deepEqual(labels({ copy: copy({ visual: "chars", message: "Pattern not found: x" }) }), [
    "copy:Visual",
    "copy-text:Pattern not found: x",
  ]);
  assert.deepEqual(labels({ copy: copy({ prompt: "?a", message: "old note" }) }), ["copy:Copy", "copy-text:?a"]);
});

const binding = (id, label, group, display) => ({ id, label, group, display });
const selectTabs = (display) =>
  Array.from({ length: 9 }, (_, i) => binding(`select-tab-${i + 1}`, `Go to Tab ${i + 1}`, "Tabs", display(i + 1)));

test("the shortcuts sheet groups bound shortcuts and collapses default tab numbers", () => {
  const groups = sheetGroups([
    binding("new-tab", "New Tab", "Tabs", "⌘T"),
    binding("move-tab-left", "Move Tab Left", "Tabs", null),
    ...selectTabs((n) => `⌘${n}`),
    binding("copy", "Copy", "Terminal", "⌘C"),
  ]);
  assert.deepEqual(groups, [
    {
      name: "Tabs",
      rows: [
        { label: "New Tab", keys: "⌘T" },
        { label: "Go to Tab 1–8, or the Last Tab", keys: "⌘1 … ⌘9" },
      ],
    },
    { name: "Terminal", rows: [{ label: "Copy", keys: "⌘C" }] },
  ]);
});

test("the command line's own keys are listed with their keys as written", () => {
  const [group] = sheetGroups([
    binding("yank", "Yank", "Smart command line", "⌃Y"),
    binding("undo", "Undo", "Smart command line", "⌘Z"),
    binding("delete-word", "Delete Previous Word", "Smart command line", "⌃W or ⌥⌫"),
  ]);
  assert.deepEqual(group.rows, [
    { label: "Yank", keys: "⌃Y" },
    { label: "Undo", keys: "⌘Z" },
    { label: "Delete Previous Word", keys: "⌃W or ⌥⌫" },
  ]);
});

test("default tab numbers off the Mac collapse too", () => {
  const [group] = sheetGroups(selectTabs((n) => `Alt+${n}`));
  assert.deepEqual(group.rows, [{ label: "Go to Tab 1–8, or the Last Tab", keys: "Alt+1 … Alt+9" }]);
});

test("rebound tab numbers are listed one by one", () => {
  const [group] = sheetGroups(selectTabs((n) => `⌃${n}`));
  assert.equal(group.rows.length, 9);
  assert.equal(group.rows[0].keys, "⌃1");
});

test("actions route by id, with tab numbers parsed", () => {
  const calls = [];
  const run = createActionRouter({
    "new-tab": () => calls.push("new-tab"),
    selectTab: (index) => calls.push(`tab ${index}`),
  });
  run("new-tab");
  run("select-tab-3");
  run("select-tab-8");
  run("select-tab-9");
  run("toString");
  assert.deepEqual(calls, ["new-tab", "tab 2", "tab 7", "tab -1"], "⌘9 is the last tab, as in Safari");
  const tabs = ["a", "b", "c"];
  assert.equal(tabs.at(tabIndexFor("select-tab-9")), "c");
  assert.equal(tabs.at(tabIndexFor("select-tab-2")), "b");
  assert.equal(tabIndexFor("select-tab-0"), null);
  assert.equal(tabIndexFor("new-tab"), null);
});

test("colours map to theme variables, the 256-colour palette and RGB", () => {
  assert.equal(cssColor(-1), "var(--term-fg)");
  assert.equal(cssColor(-2), "var(--term-bg)");
  assert.equal(cssColor(9), "var(--ansi-9)");
  assert.equal(cssColor(16), "#000000");
  assert.equal(cssColor(196), "#ff0000");
  assert.equal(cssColor(244), "#808080");
  assert.equal(cssColor(0x1000000 | 0x0a0b0c), "#0a0b0c");
});

test("runs cover one cell per plain character, else one cell or two when wide", () => {
  assert.equal(runCells([0, "ls -la", -1, -2, 0, -1]), 6);
  assert.equal(runCells([0, "──│", -1, -2, 0, -1]), 3);
  assert.equal(runCells([0, "e\u0301", -1, -2, 0, -1]), 1, "a combining mark takes no cell");
  assert.equal(runCells([0, "→", -1, -2, 0, -1]), 1);
  assert.equal(runCells([0, "中", -1, -2, 1 << 11, -1]), 2);
});

test("spans become rectangles: text runs line by line, blocks stay square", () => {
  assert.deepEqual(spanRects([2, 3, 2, 5, false], 80), [{ row: 2, col: 3, rows: 1, cols: 3 }]);
  assert.deepEqual(spanRects([1, 70, 4, 9, false], 80), [
    { row: 1, col: 70, rows: 1, cols: 10 },
    { row: 2, col: 0, rows: 2, cols: 80 },
    { row: 4, col: 0, rows: 1, cols: 10 },
  ]);
  assert.deepEqual(spanRects([1, 70, 2, 9, false], 80).length, 2, "no middle when the rows touch");
  assert.deepEqual(spanRects([1, 9, 4, 3, true], 80), [{ row: 1, col: 3, rows: 4, cols: 7 }]);
});

test("zoom steps by a point between 8 and 72", () => {
  assert.equal(zoomedFontSize(13, "zoom-in"), 14);
  assert.equal(zoomedFontSize(13, "zoom-out"), 12);
  assert.equal(zoomedFontSize(30, "zoom-reset"), 13);
  assert.equal(zoomedFontSize(72, "zoom-in"), 72);
  assert.equal(zoomedFontSize(8, "zoom-out"), 8);
  assert.equal(zoomedFontSize(30, "zoom-reset", 16), 16, "back to the Font setting's size");
});

test("font sizes stay whole points from 8 to 72 (USA-06)", () => {
  assert.deepEqual(FONT_SIZE, { MIN: 8, MAX: 72, DEFAULT: 13 });
  assert.equal(clampFontSize(8), 8);
  assert.equal(clampFontSize(72), 72);
  assert.equal(clampFontSize(7), 8);
  assert.equal(clampFontSize(73), 72);
  assert.equal(clampFontSize(14.4), 14, "rounded to a whole point");
  assert.equal(clampFontSize(14.5), 15);
  // Zoom walks every size in between and stops at each end.
  let size = 8;
  for (let i = 0; i < 100; i++) size = zoomedFontSize(size, "zoom-in");
  assert.equal(size, 72);
  for (let i = 0; i < 100; i++) size = zoomedFontSize(size, "zoom-out");
  assert.equal(size, 8);
  assert.equal(zoomedFontSize(20, "zoom-reset", 72), 72);
});

test("the exit banner gives the status, or says a signal ended the shell", () => {
  assert.equal(exitMessage(0), "The shell exited.");
  assert.equal(exitMessage(127), "The shell exited with status 127.");
  assert.equal(exitMessage(null), "The shell was terminated.");
});

test("find shows where it stands", () => {
  assert.equal(statusText(null, ""), "");
  assert.equal(statusText({ index: null, count: 0, capped: false }, "x"), "No results");
  assert.equal(statusText({ index: 3, count: 17, capped: false }, "x"), "3 of 17");
  assert.equal(statusText({ index: 1, count: 10000, capped: true }, "x"), "1 of 10,000+");
  // Still counting: what is found so far.
  assert.equal(statusText({ index: null, count: 0, capped: false, counting: true }, "x"), "Searching…");
  assert.equal(statusText({ index: null, count: 1, capped: false, counting: true }, "x"), "1 match…");
  assert.equal(statusText({ index: null, count: 1200, capped: false, counting: true }, "x"), "1,200 matches…");
  assert.equal(statusText({ index: null, count: 4, capped: false }, "x"), "4 matches");
});

test("in the find field, return goes up to older output and shift-return down", () => {
  assert.equal(fieldKeyAction({ key: "Enter", shiftKey: false }), "up");
  assert.equal(fieldKeyAction({ key: "Enter", shiftKey: true }), "down");
  assert.equal(fieldKeyAction({ key: "Escape", shiftKey: false }), "close");
  assert.equal(fieldKeyAction({ key: "a", shiftKey: false }), null);
  assert.equal(fieldKeyAction({ key: "Enter", shiftKey: false, isComposing: true }), null);
});

test("a paste that would run line by line is asked about by its lines (SEC-04)", () => {
  assert.deepEqual(pasteQuestion(3), {
    title: "Paste 3 lines?",
    message: "The program in this tab isn’t expecting a paste, so it will take each line as if you typed it and pressed Return.",
    confirm: "Paste",
  });
  assert.equal(pasteQuestion(1).title, "Paste 1 line?");
  assert.match(pasteQuestion(1).message, /take the line as if/);
});

test("confirmations name the running programs", () => {
  assert.equal(runningMessage(["vim"], "tab"), "“vim” is still running. Closing the tab will end it.");
  assert.equal(
    runningMessage(["vim", "npm", "vim"], "window"),
    "“vim” and “npm” are still running. Closing the window will end them.",
  );
  assert.equal(
    runningMessage(["a", "b", "c", "d", "e"], "quit"),
    "“a”, “b” and 3 more programs are still running. Quitting Twominal will end them.",
  );
});

test("the error view says why the shell didn't start", () => {
  const error = "The shell /opt/fish set in Settings isn’t an executable file.";
  assert.equal(failureReason({ error }), error);
  assert.equal(failureReason({ code: 1 }), "The shell exited with status 1 while starting.");
  assert.equal(failureReason({ code: 0 }), "The shell exited while starting.");
  assert.equal(failureReason({ code: null }), "The shell was terminated while starting.");
  assert.equal(failureTitle({ code: 1 }), "The shell didn’t start");
});

test("a session that failed says so, and that a report was kept (REL-02, REL-05)", () => {
  assert.equal(failureTitle({ failed: true }), "This tab stopped");
  assert.match(failureReason({ failed: true }), /Twominal ran into a problem\. A report was kept on this computer\./);
});

test("a row's text keeps its gaps and wide characters, without trailing blanks", () => {
  assert.equal(rowText(null), "");
  assert.equal(rowText([[0, "zsh:", -1, -2, 0, -1], [5, "not found ", -1, -2, 0, -1]]), "zsh: not found");
  assert.equal(rowText([[0, "中", -1, -2, 1 << 11, -1], [2, "x", -1, -2, 0, -1]]), "中x");
  assert.equal(rowText([[3, "x", -1, -2, 0, -1]]), "   x");
});

test("the shell list marks the login shell and selects the shell in use", () => {
  const choices = { shells: ["/bin/zsh", "/bin/bash", "/opt/homebrew/bin/fish"], account: "/bin/zsh" };
  const options = shellOptions({ ...choices, current: null });
  assert.deepEqual(
    options.map(({ value, login, checked }) => ({ value, login, checked })),
    [
      { value: null, login: true, checked: true },
      { value: "/bin/bash", login: false, checked: false },
      { value: "/opt/homebrew/bin/fish", login: false, checked: false },
    ],
  );
  assert.equal(shellOptions({ ...choices, current: "/bin/bash" })[1].checked, true);
  assert.equal(
    shellOptions({ ...choices, current: "/gone" })[0].checked,
    true,
    "a shell that can't run isn't listed; the login shell is offered instead",
  );
});

test("the cursor scales into a 2 px bar or underline (ANI-01)", () => {
  assert.deepEqual(cursorScales({ width: 8, height: 16 }), { beamX: 0.25, underlineY: 0.125 });
  assert.deepEqual(cursorScales({ width: 0, height: 1 }), { beamX: 1, underlineY: 1 }, "never bigger than the cell");
});

test("the smooth cursor glides from its old cell, with a trail along a row (ANI-07)", () => {
  assert.equal(glide(null, [0, 0, 0, true]), null, "nothing to glide from");
  assert.equal(glide([2, 5, 0, true], [2, 5, 2, true]), null, "a shape change is no move");
  assert.deepEqual(glide([2, 5, 0, true], [2, 8, 0, true]), {
    dx: -3,
    dy: 0,
    trail: { row: 2, col: 5, cols: 4, toRight: true },
  });
  assert.deepEqual(glide([2, 8, 0, true], [2, 6, 0, true]).trail, { row: 2, col: 6, cols: 3, toRight: false });
  assert.deepEqual(glide([1, 8, 0, true], [2, 0, 0, true]), { dx: 8, dy: -1, trail: null }, "no trail across rows");
});

test("Tab goes round the error view's buttons (USA-01)", () => {
  assert.equal(nextFocus(0, 3), 1);
  assert.equal(nextFocus(2, 3), 0, "past the last, back to the first");
  assert.equal(nextFocus(0, 3, true), 2, "⇧Tab from the first goes to the last");
  assert.equal(nextFocus(-1, 3), 0, "from outside, the first");
  assert.equal(nextFocus(-1, 3, true), 2);
  assert.equal(nextFocus(0, 0), null);
});
