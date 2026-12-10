import assert from "node:assert/strict";
import { test } from "node:test";

import { CommandLine } from "../../src/js/command-line.js";
import { adoptFields, canMove, dragZone, insertionIndex, tabState } from "../../src/js/tab-move.js";

function tab(fields = {}) {
  const commandLine = new CommandLine("git status", 4);
  commandLine.undos = [{ text: "git", cursor: 3 }];
  commandLine.redos = [{ text: "git status -s", cursor: 13 }];
  commandLine.kills = ["--short"];
  commandLine.group = { kind: "insert", text: "git status", cursor: 4 };
  commandLine.suggested = "git status --porcelain";
  return {
    id: 4,
    title: "vim",
    windowTitle: "vim — ~/src",
    session: 7,
    private: true,
    where: { cwd: "/tmp", cwdFrom: null },
    line: { state: "prompt", seq: 3 },
    commandLine,
    commandLineOff: false,
    vim: { mode: "normal" },
    pending: [{ text: "ls\r" }, { paste: "a b" }],
    ready: true,
    failed: false,
    bell: true,
    completion: { open: true },
    view: {},
    ...fields,
  };
}

test("a moved tab keeps its line, its history of edits and its privacy (USA-02)", () => {
  const state = JSON.parse(JSON.stringify(tabState(tab())));
  const fields = adoptFields(state);
  assert.equal(fields.title, "vim");
  assert.equal(fields.windowTitle, "vim — ~/src");
  assert.equal(fields.private, true, "a private tab stays private");
  assert.deepEqual(fields.where, { cwd: "/tmp", cwdFrom: null });
  assert.deepEqual(fields.line, { state: "prompt", seq: 3 });
  assert.deepEqual(fields.pending, [{ text: "ls\r" }, { paste: "a b" }], "typing held for the shell goes too");
  assert.equal(fields.ready, true);
  assert.equal(fields.bell, true);
  assert.equal(fields.vimMode, "normal");
  assert.equal(fields.failure, null);

  const line = fields.commandLine;
  assert.ok(line instanceof CommandLine);
  assert.equal(line.text, "git status");
  assert.equal(line.cursor, 4);
  assert.deepEqual(line.undos, [{ text: "git", cursor: 3 }]);
  assert.deepEqual(line.redos, [{ text: "git status -s", cursor: 13 }]);
  assert.deepEqual(line.kills, ["--short"]);
  assert.equal(line.group, null, "the next edit starts a step of its own");
  assert.equal(line.suggested, "", "suggestions are asked for again");
  assert.ok(!("completion" in fields) && !("view" in fields) && !("id" in fields), "nothing of the moment goes");
});

test("a tab whose shell didn't start moves with its error view", () => {
  const failure = { cause: { code: 127 }, detail: "zsh: not found" };
  const failed = tab({ session: null, failed: true, failure, ready: false });
  assert.equal(canMove(failed), true);
  const fields = adoptFields(JSON.parse(JSON.stringify(tabState(failed))));
  assert.deepEqual(fields.failure, failure);
  assert.equal(fields.ready, false);
});

test("Vim's passing modes end as Normal in the new window", () => {
  assert.equal(adoptFields(tabState(tab({ vim: { mode: "visual" } }))).vimMode, "normal");
  assert.equal(adoptFields(tabState(tab({ vim: { mode: "insert" } }))).vimMode, "insert");
  assert.equal(adoptFields(tabState(tab({ vim: null }))).vimMode, null);
});

test("a tab moves only when no answer is on its way to this window", () => {
  assert.equal(canMove(tab()), true);
  assert.equal(canMove(tab({ session: null })), false, "its shell is starting");
  assert.equal(canMove(tab({ entering: { seq: 3 } })), false, "↩ waits to hear what the command did");
  assert.equal(canMove(tab({ resumed: { seq: 3 } })), false, "a program is open at its prompt");
  assert.equal(canMove(tab({ moving: true })), false, "it is on its way already");
  assert.equal(canMove(null), false);
});

test("a command line from elsewhere is taken only as far as it makes sense", () => {
  const line = CommandLine.fromState({ text: "ls", cursor: 99, undos: [{ text: "l", cursor: -4 }, null], kills: [3, "x"] });
  assert.equal(line.cursor, 2);
  assert.deepEqual(line.undos, [{ text: "l", cursor: 0 }]);
  assert.deepEqual(line.kills, ["x"]);
  assert.equal(CommandLine.fromState(null).text, "");
});

test("a dropped tab goes after the tabs whose middle it passed", () => {
  const rects = [
    { left: 0, width: 100 },
    { left: 100, width: 100 },
    { left: 200, width: 100 },
  ];
  assert.equal(insertionIndex(10, rects), 0);
  assert.equal(insertionIndex(60, rects), 1);
  assert.equal(insertionIndex(160, rects), 2);
  assert.equal(insertionIndex(290, rects), 3);
  assert.equal(insertionIndex(null, rects), 3, "merged tabs go at the end");
  assert.equal(insertionIndex(50, []), 0);
});

test("a tab leaves the bar once dragged well off it", () => {
  assert.equal(dragZone(0), "bar");
  assert.equal(dragZone(-20), "bar");
  assert.equal(dragZone(30), "out");
  assert.equal(dragZone(-30), "out");
});
