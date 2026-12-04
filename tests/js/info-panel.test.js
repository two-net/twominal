import assert from "node:assert/strict";
import { test } from "node:test";

import { InfoPanelView, layoutPanel, listingPanel, notePanel } from "../../src/js/info-panel.js";

const entry = (name, kind = "file") => ({ name, kind, symlink: false, executable: false });

test("a note is a line, its text cut to fit beside the name", () => {
  assert.deepEqual(layoutPanel(notePanel("ls", "list directory contents"), { cols: 80, maxRows: 10 }), {
    note: { name: "ls", text: "list directory contents" },
    height: 1,
  });
  const narrow = layoutPanel(notePanel("ls", "list directory contents"), { cols: 16, maxRows: 10 });
  assert.equal(narrow.note.text, "list dire…", "14 cells inside the padding: 2 for the name, 2 between");
  assert.deepEqual(layoutPanel(notePanel("Permission denied"), { cols: 80, maxRows: 10 }).note, {
    name: "Permission denied",
    text: "",
  });
});

test("a listing shows its directory over its entries in columns, directories marked", () => {
  const panel = listingPanel({ dir: "~/src", entries: [entry("app", "dir"), entry("a.txt"), entry("b.txt")], truncated: false });
  assert.deepEqual(
    panel.listing.items.map((item) => [item.display, item.kind]),
    [
      ["app/", "directory"],
      ["a.txt", "file"],
      ["b.txt", "file"],
    ],
  );
  const layout = layoutPanel(panel, { cols: 80, maxRows: 10 });
  assert.equal(layout.title, "~/src");
  assert.equal(layout.menu.rows.length, 1, "all three fit on a row");
  assert.equal(layout.more, "");
  assert.equal(layout.height, 2);
});

test("a long listing says how much more there is, and an empty one says so", () => {
  const entries = Array.from({ length: 30 }, (_, i) => entry(`file-${String(i).padStart(2, "0")}`));
  const long = layoutPanel(listingPanel({ dir: "/tmp", entries, truncated: false }), { cols: 20, maxRows: 3 });
  assert.equal(long.menu.columns, 2);
  assert.equal(long.menu.rows.length, 3);
  assert.equal(long.more, "and 24 more");
  assert.equal(long.height, 5, "title, three rows and the line under them");
  const cut = layoutPanel(listingPanel({ dir: "/tmp", entries, truncated: true }), { cols: 20, maxRows: 3 });
  assert.equal(cut.more, "and 24 more, and others", "the directory held more than was read");
  const empty = layoutPanel(listingPanel({ dir: "/tmp/x", entries: [], truncated: false }), { cols: 20, maxRows: 3 });
  assert.equal(empty.more, "Empty");
  assert.equal(empty.height, 2);
});

function fakeDocument() {
  const element = (tag) => {
    const node = {
      tag,
      children: [],
      attributes: {},
      listeners: {},
      style: { props: {}, setProperty: (name, value) => (node.style.props[name] = value) },
      className: "",
      textContent: "",
      setAttribute: (name, value) => (node.attributes[name] = value),
      addEventListener: (type, listener) => (node.listeners[type] = listener),
      append: (...children) => node.children.push(...children),
      replaceChildren: () => (node.children = []),
      get text() {
        return node.textContent + node.children.map((child) => child.text).join("");
      },
    };
    return node;
  };
  return { createElement: element };
}

test("the panel draws a note, or a listing with each entry's kind", () => {
  let closed = 0;
  const view = new InfoPanelView(fakeDocument(), { close: () => closed++ });
  assert.equal(view.element.attributes.role, "status");

  view.render(layoutPanel(notePanel("git commit", "Record changes to the repository"), { cols: 80, maxRows: 10 }));
  const [note] = view.element.children;
  assert.deepEqual(
    note.children.map((part) => [part.className, part.text]),
    [
      ["info-name", "git commit"],
      ["info-text", "Record changes to the repository"],
    ],
  );

  const listing = listingPanel({ dir: "~", entries: [entry("src", "dir"), entry("notes.md")], truncated: false });
  view.render(layoutPanel(listing, { cols: 80, maxRows: 10 }));
  const [title, row] = view.element.children;
  assert.equal(title.text, "~");
  assert.deepEqual(
    row.children.map((item) => [item.className, item.text]),
    [
      ["completion-item kind-directory", "src/"],
      ["completion-item kind-file", "notes.md"],
    ],
  );
  assert.equal(view.element.children.length, 2, "nothing more to say");

  view.element.listeners.mousedown({ preventDefault: () => {} });
  assert.equal(closed, 1, "a click closes it");
});
