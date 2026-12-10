import assert from "node:assert/strict";
import { test } from "node:test";

import {
  CompletionMenu,
  CompletionMenuView,
  fitText,
  layoutMenu,
  menuKeyAction,
  moreText,
  textWidth,
} from "../../src/js/completion-menu.js";

const key = (name, mods = {}) => ({
  key: name,
  ctrlKey: Boolean(mods.ctrl),
  altKey: Boolean(mods.alt),
  shiftKey: Boolean(mods.shift),
  metaKey: Boolean(mods.cmd),
});

const item = (display, description = "", kind = "file") => ({ text: `${display} `, display, description, kind });

/** A completion of the word at 4 to 6 with these candidates. */
const completion = (items, total = items.length) => ({ start: 4, end: 6, candidates: items, total });

test("the open menu takes Tab, ⇧Tab, the arrows, ↩ and Esc (SCL-32)", () => {
  assert.deepEqual(menuKeyAction(key("Tab")), { move: 1 });
  assert.deepEqual(menuKeyAction(key("Tab", { shift: true })), { move: -1 });
  assert.deepEqual(menuKeyAction(key("ArrowRight")), { move: 1 });
  assert.deepEqual(menuKeyAction(key("ArrowLeft")), { move: -1 });
  assert.deepEqual(menuKeyAction(key("ArrowDown")), { moveRow: 1 });
  assert.deepEqual(menuKeyAction(key("ArrowUp")), { moveRow: -1 });
  assert.deepEqual(menuKeyAction(key("Enter")), { accept: true });
  assert.deepEqual(menuKeyAction(key("Escape")), { close: true });
  // Everything else goes on to the command line: typing filters, other keys close the menu.
  assert.equal(menuKeyAction(key("a")), null);
  assert.equal(menuKeyAction(key("Backspace")), null);
  assert.equal(menuKeyAction(key("Enter", { shift: true })), null);
  assert.equal(menuKeyAction(key("ArrowRight", { alt: true })), null);
  assert.equal(menuKeyAction(key("Tab", { ctrl: true })), null);
});

test("the selection moves round, by candidate or by row", () => {
  const menu = new CompletionMenu(completion(["a", "b", "c", "d", "e"].map((name) => item(name))));
  assert.equal(menu.selected, 0);
  menu.move(-1);
  assert.equal(menu.selected, 4);
  menu.move(2);
  assert.equal(menu.selected, 1);
  // Two columns: a b / c d / e.
  menu.moveRow(1, 2);
  assert.equal(menu.selected, 3);
  menu.moveRow(1, 2);
  assert.equal(menu.selected, 4, "to the short last row's last candidate");
  menu.moveRow(1, 2);
  assert.equal(menu.selected, 0, "round to the top");
  menu.moveRow(-1, 2);
  assert.equal(menu.selected, 4);
  assert.deepEqual(menu.chosen, { start: 4, text: "e " });
});

test("filtering keeps the selected candidate while it is still there", () => {
  const menu = new CompletionMenu(completion([item("main.rs"), item("make.sh"), item("Makefile")]));
  menu.move(1);
  menu.update({ start: 4, end: 7, candidates: [item("make.sh"), item("Makefile")], total: 2 });
  assert.equal(menu.chosen.text, "make.sh ");
  assert.equal(menu.end, 7);
  menu.update({ start: 4, end: 8, candidates: [item("Makefile")], total: 1 });
  assert.equal(menu.chosen.text, "Makefile ");
  menu.update({ start: 4, end: 9, candidates: [], total: 0 });
  assert.equal(menu.empty, true);
  assert.equal(menu.chosen, null);
  menu.update({ start: 4, end: 8, candidates: [item("main.rs"), item("Makefile")], total: 2 });
  assert.equal(menu.selected, 0, "the first, once the selection is gone");
});

test("candidates run row by row in columns as wide as the widest (SCL-32)", () => {
  const items = [item("-a", "All"), item("-l", "Long format"), item("-R", "Recursive"), item("-t", "By time")];
  const menu = new CompletionMenu(completion(items));
  // Each column: a name of 2 cells, a gap of 2, and a description of 11, with 2 around it.
  const layout = layoutMenu(menu, { cols: 40, maxRows: 10 });
  assert.equal(layout.width, 15);
  assert.equal(layout.nameWidth, 2);
  assert.equal(layout.columns, 2);
  assert.deepEqual(
    layout.rows.map((cells) => cells.map((cell) => cell.index)),
    [
      [0, 1],
      [2, 3],
    ],
  );
  assert.deepEqual(layout.rows[0][1], { index: 1, name: "-l", description: "Long format" });
  assert.equal(layout.more, 0);
  assert.equal(layout.height, 2);
  assert.equal(layoutMenu(menu, { cols: 80, maxRows: 10 }).columns, 4);
});

test("a narrow grid cuts descriptions, then names, to fit", () => {
  const long = item("very-long-command-name", "What the very long command does, at length");
  const menu = new CompletionMenu(completion([long, item("x", "Short")]));
  const wide = layoutMenu(menu, { cols: 50, maxRows: 10 });
  assert.equal(wide.columns, 1);
  assert.equal(wide.width, 48);
  assert.equal(wide.rows[0][0].name, "very-long-command-name");
  assert.equal(wide.rows[0][0].description, "What the very long comm…");
  const narrow = layoutMenu(menu, { cols: 30, maxRows: 10 });
  assert.equal(narrow.width, 28);
  assert.equal(narrow.rows[0][0].description, "What the ve…");
  assert.equal(narrow.rows[0][0].name, "very-long-com…");
  assert.equal(textWidth(narrow.rows[0][0].name) + 2 + textWidth(narrow.rows[0][0].description), 28);
  // Wide characters count as two cells.
  assert.equal(textWidth("文件.txt"), 8);
  assert.equal(fitText("文件文件.txt", 6), "文件…");
  assert.equal(fitText("abc", 3), "abc");
  assert.equal(fitText("abc", 0), "");
});

test("at most the set number of rows show, scrolled to the selection, with how many more (SCL-36)", () => {
  const items = Array.from({ length: 30 }, (_, n) => item(`file${String(n).padStart(2, "0")}`));
  const menu = new CompletionMenu(completion(items, 2_500));
  // Columns of 6 cells and 2 around: 2 columns, 15 rows, 4 of them shown.
  let layout = layoutMenu(menu, { cols: 17, maxRows: 4 });
  assert.equal(layout.columns, 2);
  assert.equal(layout.rows.length, 4);
  assert.equal(layout.more, 2_500 - 8);
  assert.equal(layout.height, 5);
  assert.equal(moreText(layout.more), "and 2,492 more");
  menu.selected = 13;
  layout = layoutMenu(menu, { cols: 17, maxRows: 4 });
  assert.equal(layout.top, 3, "row 6 shows at the bottom");
  menu.top = layout.top;
  menu.selected = 8;
  assert.equal(layoutMenu(menu, { cols: 17, maxRows: 4 }).top, 3, "it stays put while the selection shows");
  menu.selected = 2;
  assert.equal(layoutMenu(menu, { cols: 17, maxRows: 4 }).top, 1);
  menu.selected = 29;
  menu.top = 0;
  layout = layoutMenu(menu, { cols: 17, maxRows: 4 });
  assert.equal(layout.top, 11);
  assert.deepEqual(layout.rows.at(-1).map((cell) => cell.index), [28, 29]);
});

test("a menu with nothing left says so in one row", () => {
  const menu = new CompletionMenu(completion([]));
  assert.deepEqual(layoutMenu(menu, { cols: 80, maxRows: 10 }), {
    rows: [],
    columns: 1,
    width: 0,
    nameWidth: 0,
    top: 0,
    more: 0,
    height: 1,
  });
});

/** Just enough of a document to render into. */
function fakeDocument() {
  const element = () => {
    const node = {
      children: [],
      attributes: {},
      dataset: {},
      style: { setProperty: () => {} },
      className: "",
      id: "",
      textContent: "",
      setAttribute: (name, value) => (node.attributes[name] = value),
      addEventListener: () => {},
      append: (...children) => node.children.push(...children),
      replaceChildren: () => (node.children = []),
    };
    return node;
  };
  return { createElement: element };
}

test("the menu's options say which of how many they are, the selected one's id given (USA-05)", () => {
  const view = new CompletionMenuView(fakeDocument(), { pick: () => {} });
  const menu = new CompletionMenu(completion([item("one"), item("two"), item("three")], 40));
  menu.move(1);
  const selectedId = view.render(menu, layoutMenu(menu, { cols: 80, maxRows: 10 }));
  const options = view.element.children.flatMap((row) => row.children ?? []).filter((node) => node.attributes.role === "option");
  assert.equal(view.element.id, "completions");
  assert.deepEqual(
    options.map((option) => [option.id, option.attributes["aria-posinset"], option.attributes["aria-setsize"]]),
    [
      ["completion-option-0", "1", "40"],
      ["completion-option-1", "2", "40"],
      ["completion-option-2", "3", "40"],
    ],
  );
  assert.equal(selectedId, "completion-option-1");
  assert.equal(view.element.attributes["aria-activedescendant"], undefined, "the input has it, not the list");
  const none = new CompletionMenu(completion([]));
  assert.equal(view.render(none, layoutMenu(none, { cols: 80, maxRows: 10 })), null);
});
