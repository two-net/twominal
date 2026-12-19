import assert from "node:assert/strict";
import { test } from "node:test";

import {
  HistorySearch,
  HistorySearchView,
  HistoryWalk,
  layoutSearch,
  matchRuns,
  oneLine,
  relativeTime,
  searchKeyAction,
} from "../../src/js/history.js";

const key = (name, mods = {}) => ({
  key: name,
  code: /^[a-z]$/.test(name) ? `Key${name.toUpperCase()}` : name,
  ctrlKey: Boolean(mods.ctrl),
  altKey: Boolean(mods.alt),
  shiftKey: Boolean(mods.shift),
  metaKey: Boolean(mods.cmd),
});

test("↑ walks back one command at a time, and ↓ forward to the line as typed (SCL-41)", () => {
  const walk = new HistoryWalk("main", 4);
  const [own, other] = [{ own: true, seq: 4 }, { own: false, seq: 9 }];
  // Nothing found yet: the backend looks for the newest.
  assert.deepEqual(walk.older(), { fetch: null });
  // AT-08: `git checkout main`, with `main` marked.
  assert.equal(walk.add({ cmd: "git checkout main", place: own }), "git checkout main");
  assert.deepEqual(walk.matchRange("git checkout main"), [13, 17]);
  assert.deepEqual(walk.older(), { fetch: own }, "past the last one found");
  assert.equal(walk.add({ cmd: "vim main.rs", place: other }), "vim main.rs");
  assert.deepEqual(walk.older(), { fetch: other });
  assert.equal(walk.add(null), null, "no more");
  assert.equal(walk.older(), null, "and none asked for again");

  assert.deepEqual(walk.newer(), { cmd: "git checkout main" });
  assert.deepEqual(walk.newer(), { text: "main", cursor: 4 }, "past the newest, as typed");
  assert.equal(walk.newer(), null);
  // Found ones come again without asking.
  assert.deepEqual(walk.older(), { cmd: "git checkout main" });
  assert.deepEqual(walk.older(), { cmd: "vim main.rs" });

  // An empty line walks through everything, with nothing marked.
  const all = new HistoryWalk("", 0);
  assert.equal(all.matchRange("ls"), null);
  assert.equal(new HistoryWalk("x", 1).matchRange("ls"), null);
});

const found = (cmd, extra = {}) => ({ cmd, dir: "~/src", time: 0, ranges: [], ...extra });

test("history search keeps its selection for the same text, and starts over for new text", () => {
  const search = new HistorySearch();
  assert.equal(search.chosen, null);
  search.update({ items: ["c", "b", "a"].map((cmd) => found(cmd)), total: 3 }, "");
  assert.equal(search.chosen, "c");
  search.move(1);
  search.move(5);
  assert.equal(search.chosen, "a", "stops at the oldest");
  search.move(-9);
  assert.equal(search.chosen, "c", "and at the newest");
  search.move(1);
  // The history changed: a new command came in, the selected one stays selected.
  search.update({ items: ["d", "c", "b", "a"].map((cmd) => found(cmd)), total: 4 }, "");
  assert.equal(search.chosen, "b");
  // Deleted elsewhere: the selection stays at its place.
  search.update({ items: ["d", "c", "a"].map((cmd) => found(cmd)), total: 3 }, "");
  assert.equal(search.chosen, "a");
  // New text typed: the best match.
  search.top = 2;
  search.update({ items: ["a", "d"].map((cmd) => found(cmd)), total: 2 }, "a");
  assert.equal(search.chosen, "a");
  assert.equal(search.top, 0);

  search.remove("a");
  assert.equal(search.chosen, "d");
  assert.equal(search.total, 1);
  search.update({ items: [], total: 0 }, "zz");
  assert.ok(search.empty);
  assert.equal(search.chosen, null);
});

test("more commands are asked for as the selection nears the last of a full answer", () => {
  const search = new HistorySearch();
  const items = Array.from({ length: search.limit }, (_, i) => found(`cmd ${i}`));
  search.update({ items, total: 500 }, "");
  assert.equal(search.wantsMore, false);
  search.move(95);
  assert.equal(search.wantsMore, true);
  search.askMore();
  assert.equal(search.limit, 200);
  assert.equal(search.wantsMore, false, "until the answer comes");
  // All there is: nothing more to ask for.
  search.update({ items: items.slice(0, 50), total: 50 }, "x");
  search.move(49);
  assert.equal(search.wantsMore, false);
});

test("open, history search takes ↑ ↓ ⌃P ⌃N ⌃R, pages, ↩, Esc and delete (SCL-42, SCL-44)", () => {
  assert.deepEqual(searchKeyAction(key("ArrowUp")), { move: -1 });
  assert.deepEqual(searchKeyAction(key("ArrowDown")), { move: 1 });
  assert.deepEqual(searchKeyAction(key("p", { ctrl: true })), { move: -1 });
  assert.deepEqual(searchKeyAction(key("n", { ctrl: true })), { move: 1 });
  assert.deepEqual(searchKeyAction(key("r", { ctrl: true })), { move: 1 });
  assert.deepEqual(searchKeyAction(key("PageDown")), { page: 1 });
  assert.deepEqual(searchKeyAction(key("PageUp")), { page: -1 });
  assert.deepEqual(searchKeyAction(key("Enter")), { accept: true });
  assert.deepEqual(searchKeyAction(key("Escape")), { close: true });
  assert.deepEqual(searchKeyAction(key("g", { ctrl: true })), { close: true });
  assert.deepEqual(searchKeyAction(key("Delete", { shift: true })), { remove: true });
  assert.deepEqual(searchKeyAction(key("Backspace", { cmd: true })), { remove: true });
  // Everything else goes to the line: editing filters, other keys close the search first.
  assert.equal(searchKeyAction(key("a")), null);
  assert.equal(searchKeyAction(key("Backspace")), null);
  assert.equal(searchKeyAction(key("Delete")), null);
  assert.equal(searchKeyAction(key("Tab")), null);
  assert.equal(searchKeyAction(key("ArrowLeft")), null);
  assert.equal(searchKeyAction(key("v", { cmd: true })), null);
  assert.equal(searchKeyAction(key("ArrowUp", { alt: true })), null);
});

test("when a command ran reads as time ago, then as a date", () => {
  const now = Date.UTC(2026, 11, 3, 12) / 1000;
  assert.equal(relativeTime(0, now), "", "unknown");
  assert.equal(relativeTime(now - 30, now), "just now");
  assert.equal(relativeTime(now - 5 * 60, now), "5m ago");
  assert.equal(relativeTime(now - 3 * 3600, now), "3h ago");
  assert.equal(relativeTime(now - 2 * 86400, now), "2d ago");
  assert.equal(relativeTime(Date.UTC(2026, 2, 4, 12) / 1000, now), "Mar 4");
  assert.equal(relativeTime(Date.UTC(2024, 2, 4, 12) / 1000, now), "Mar 4, 2024");
  assert.equal(relativeTime(now + 100, now), "just now", "a clock gone back");
});

test("a command shows on one row, cut to fit, with what matched marked", () => {
  assert.equal(oneLine("for x\ndo\techo"), "for x↵do echo");
  assert.deepEqual(matchRuns("git checkout main", [[13, 17]], 40), [
    ["git checkout ", false],
    ["main", true],
  ]);
  assert.deepEqual(matchRuns("git checkout main", [[0, 1], [4, 5]], 8), [
    ["g", true],
    ["it ", false],
    ["c", true],
    ["he…", false],
  ]);
  // A wide character that doesn't fit before the ellipsis goes, matched or not.
  assert.deepEqual(matchRuns("世界abc", [[1, 2]], 4), [["世…", false]]);
  assert.deepEqual(matchRuns("echo 😀 ok", [[8, 10]], 20), [
    ["echo 😀 ", false],
    ["ok", true],
  ]);
});

/** A search showing `items`, `total` in all, the `selected` one. */
function searching(items, total = items.length, selected = 0) {
  const search = new HistorySearch();
  search.update({ items, total }, "");
  search.selected = selected;
  return search;
}

test("history search lays out a row a command, with where and when it ran (SCL-42)", () => {
  const now = Date.UTC(2026, 11, 3, 12) / 1000;
  const items = [
    found("git checkout main", { time: now - 120, ranges: [[13, 17]] }),
    found("for x in a\ndo :\ndone", { dir: "/tmp", time: now - 7200 }),
    found("ls", { dir: null }),
  ];
  const layout = layoutSearch(searching(items), { cols: 60, maxRows: 10, now });
  assert.equal(layout.width, 58);
  assert.equal(layout.height, 3);
  assert.equal(layout.more, 0);
  assert.deepEqual(
    layout.rows.map((row) => [row.index, row.runs, row.meta]),
    [
      [0, [["git checkout ", false], ["main", true]], "~/src · 2m ago"],
      [1, [["for x in a↵do :↵done", false]], "/tmp · 2h ago"],
      [2, [["ls", false]], ""],
    ],
  );

  // Narrow: where and when give way, then the command is cut.
  const narrow = layoutSearch(searching(items), { cols: 20, maxRows: 10, now });
  assert.deepEqual(narrow.rows[0].meta, "");
  assert.deepEqual(narrow.rows[1].runs, [["for x in a↵do :↵d…", false]]);
});

test("history search shows at most so many rows, scrolled to the selection, and how many more", () => {
  const items = Array.from({ length: 30 }, (_, i) => found(`cmd ${i}`));
  const search = searching(items, 1200, 0);
  const at = (selected) => {
    search.selected = selected;
    const layout = layoutSearch(search, { cols: 80, maxRows: 10, now: 0 });
    search.top = layout.top;
    return layout;
  };
  let layout = at(0);
  assert.equal(layout.rows.length, 10);
  assert.equal(layout.more, 1190, "the rest of all that match");
  assert.equal(layout.height, 11);
  layout = at(14);
  assert.deepEqual([layout.top, layout.rows[0].index, layout.rows.at(-1).index], [5, 5, 14]);
  layout = at(10);
  assert.equal(layout.top, 5, "stays while the selection is in sight");
  layout = at(2);
  assert.equal(layout.top, 2);

  const none = layoutSearch(searching([]), { cols: 80, maxRows: 10, now: 0 });
  assert.deepEqual([none.rows, none.height], [[], 1]);
});

/** Just enough of a document to render into. */
function fakeDocument() {
  const element = (tag) => {
    const node = {
      tag,
      children: [],
      attributes: {},
      dataset: {},
      style: { props: {}, setProperty: (name, value) => (node.style.props[name] = value) },
      className: "",
      id: "",
      textContent: "",
      setAttribute: (name, value) => (node.attributes[name] = value),
      removeAttribute: (name) => delete node.attributes[name],
      addEventListener: () => {},
      append: (...children) => node.children.push(...children),
      replaceChildren: () => (node.children = []),
      get text() {
        return node.textContent + node.children.map((child) => (typeof child === "string" ? child : child.text)).join("");
      },
    };
    return node;
  };
  return { createElement: element };
}

test("history search draws its rows, the selected one and the matches marked", () => {
  const view = new HistorySearchView(fakeDocument(), { pick: () => {} });
  const items = [found("git checkout main", { ranges: [[13, 17]] }), found("ls")];
  const search = searching(items, 5, 1);
  const selectedId = view.render(search, layoutSearch(search, { cols: 60, maxRows: 10, now: 0 }));
  const [first, second, note] = view.element.children;
  assert.equal(view.element.attributes.role, "listbox");
  assert.equal(view.element.id, "history-results");
  assert.equal(view.element.style.props["--width"], 58);
  assert.equal(first.attributes["aria-selected"], "false");
  assert.equal(second.attributes["aria-selected"], "true");
  // The input points screen readers to the selected option, by its place (USA-05).
  assert.equal(second.id, "history-option-1");
  assert.equal(selectedId, "history-option-1");
  assert.deepEqual([second.attributes["aria-posinset"], second.attributes["aria-setsize"]], ["2", "5"]);
  assert.equal(view.element.attributes["aria-activedescendant"], undefined, "the input has it, not the list");
  const [command, meta] = first.children;
  assert.equal(command.text, "git checkout main");
  assert.equal(command.children[1].className, "history-match");
  assert.equal(command.children[1].textContent, "main");
  assert.equal(meta.text, "~/src");
  assert.equal(note.text, "and 3 more");

  const none = view.render(searching([]), layoutSearch(searching([]), { cols: 60, maxRows: 10, now: 0 }));
  assert.equal(view.element.children[0].text, "No matches");
  assert.equal(none, null);
});
