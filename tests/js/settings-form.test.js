import assert from "node:assert/strict";
import { test } from "node:test";

import { checkAbbreviations } from "../../src/js/abbreviations.js";
import {
  abbreviationRows,
  abbreviationsTable,
  acceleratorFromEvent,
  controlFor,
  modifierGlyphs,
  otherProblemText,
  problemText,
  problemsByField,
  readNumber,
  sectionsWithProblems,
  shortcutGroups,
} from "../../src/js/settings-form.js";

const press = (code, modifiers = {}) => ({
  code,
  metaKey: false,
  ctrlKey: false,
  altKey: false,
  shiftKey: false,
  ...modifiers,
});

test("each setting gets the control its type or its key calls for", () => {
  assert.equal(controlFor({ key: "general.visual-bell", type: "bool" }), "check");
  assert.equal(controlFor({ key: "appearance.theme", type: "choice" }), "select");
  assert.equal(controlFor({ key: "text.font-size", type: "integer" }), "number");
  assert.equal(controlFor({ key: "text.line-height", type: "number" }), "number");
  assert.equal(controlFor({ key: "vim.escape-keys", type: "text" }), "text");
  assert.equal(controlFor({ key: "text.font-family", type: "text" }), "font");
  assert.equal(controlFor({ key: "shell.path", type: "text" }), "shell");
  assert.equal(controlFor({ key: "command-line.abbreviations", type: "table" }), "abbreviations");
  assert.equal(controlFor({ key: "keyboard.shortcuts", type: "table" }), "shortcuts");
  assert.equal(controlFor({ key: "appearance.colors.dark", type: "table" }), "colors");
  assert.equal(controlFor({ key: "someday.table", type: "table" }), "file", "a new table is edited in the file");
});

test("a number field gives a number once one is typed", () => {
  assert.equal(readNumber(" 14 "), 14);
  assert.equal(readNumber("1.25"), 1.25);
  assert.equal(readNumber(""), null);
  assert.equal(readNumber("1e"), null);
  assert.equal(readNumber("abc"), null);
});

test("problems go to their setting, a table's entries to the table, the rest to the top", () => {
  const keys = ["text.font-size", "command-line.abbreviations", "command-line.enabled"];
  const problems = [
    { key: "text.font-size", message: "must be a whole number from 8 to 72" },
    { key: 'command-line.abbreviations."g co"', message: "isn’t one word" },
    { key: "text.nonsense", message: "isn’t a setting" },
    { key: "", message: "line 1, column 6: expected `]`" },
  ];
  const { byField, other } = problemsByField(problems, keys);
  assert.deepEqual([...byField.keys()], ["text.font-size", "command-line.abbreviations"]);
  assert.deepEqual(
    other.map((problem) => problem.key),
    ["text.nonsense", ""],
  );
  assert.equal(
    problemText(problems[0], "text.font-size"),
    "In the settings file, this must be a whole number from 8 to 72. The default is used instead.",
  );
  assert.equal(
    problemText(problems[1], "command-line.abbreviations"),
    "In the settings file, \"g co\": isn’t one word. It’s left out.",
  );
  assert.equal(otherProblemText(problems[2]), "text.nonsense isn’t a setting");
  assert.equal(otherProblemText(problems[3]), "The settings file: line 1, column 6: expected `]`");
  assert.deepEqual([...sectionsWithProblems(problems)], ["text", "command-line"], "the file itself marks none");
  assert.equal(problemsByField([], keys).other.length, 0);
});

test("abbreviations go between the file's table and the editor's rows", () => {
  const table = {
    gco: "git checkout",
    L: { expansion: "| less", anywhere: true },
    gp: { expansion: "git push", description: "Push the branch" },
  };
  const rows = abbreviationRows(table);
  assert.deepEqual(rows, [
    { name: "gco", expansion: "git checkout", description: "", anywhere: false },
    { name: "L", expansion: "| less", description: "", anywhere: true },
    { name: "gp", expansion: "git push", description: "Push the branch", anywhere: false },
  ]);
  assert.deepEqual(abbreviationsTable(checkAbbreviations(rows).valid), table, "the round trip changes nothing");
  assert.deepEqual(abbreviationRows(undefined), []);
});

test("the Keyboard section lists the menu's shortcuts to change and the fixed keys to see", () => {
  const bindings = [
    { id: "new-tab", label: "New Tab", group: "Tabs", display: "⌥⌘T", defaultDisplay: "⌘T", customized: true, kind: "custom" },
    { id: "close-tab", label: "Close Tab", group: "Tabs", display: null, defaultDisplay: "⌘W", customized: true, kind: "custom" },
    { id: "quit", label: "Quit Twominal", group: "Tabs", display: "⌘Q", defaultDisplay: "⌘Q", customized: false, kind: "predefined" },
    { id: "hide-others", label: "Hide Others", group: "Tabs", display: null, defaultDisplay: null, customized: false, kind: "predefined" },
    { id: "history-search", label: "Interactive History Search", group: "Command Line", display: "⌃R", defaultDisplay: "⌃R", customized: false, kind: "key" },
  ];
  const groups = shortcutGroups(bindings);
  assert.deepEqual(
    groups.map((group) => group.name),
    ["Tabs", "Command Line"],
  );
  assert.deepEqual(
    groups[0].rows.map((row) => [row.id, row.editable]),
    [
      ["new-tab", true],
      ["close-tab", true],
      ["quit", false],
    ],
    "an unbound action of the menu's own is listed, a standard one without a key is not",
  );
  assert.equal(groups[0].rows[0].defaultDisplay, "⌘T");
  assert.equal(groups[1].rows[0].editable, false);
});

test("a key pressed while recording becomes an accelerator the backend reads", () => {
  assert.deepEqual(acceleratorFromEvent(press("KeyT", { metaKey: true, altKey: true })), {
    accelerator: "Cmd+Alt+T",
    display: "⌥⌘T",
    bindable: true,
  });
  assert.deepEqual(acceleratorFromEvent(press("BracketLeft", { metaKey: true, shiftKey: true })), {
    accelerator: "Cmd+Shift+BracketLeft",
    display: "⇧⌘[",
    bindable: true,
  });
  assert.equal(acceleratorFromEvent(press("Digit3", { ctrlKey: true })).accelerator, "Ctrl+3");
  assert.equal(acceleratorFromEvent(press("ArrowUp", { metaKey: true })).accelerator, "Cmd+Up");
  assert.equal(acceleratorFromEvent(press("Comma", { metaKey: true })).display, "⌘,");
  assert.equal(acceleratorFromEvent(press("F5")).bindable, true, "a function key needs no modifier");
  assert.equal(acceleratorFromEvent(press("KeyT", { shiftKey: true })).bindable, false, "⇧T would type a T");
  assert.equal(acceleratorFromEvent(press("MetaLeft", { metaKey: true })), null, "a modifier alone waits");
  assert.equal(acceleratorFromEvent(press("NumpadAdd", { metaKey: true })), null);
  assert.equal(acceleratorFromEvent(press("F25")), null);
  assert.equal(modifierGlyphs(press("KeyA", { metaKey: true, ctrlKey: true, altKey: true, shiftKey: true })), "⌃⌥⇧⌘");
});
