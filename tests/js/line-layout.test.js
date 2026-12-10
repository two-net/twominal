import assert from "node:assert/strict";
import { test } from "node:test";

import { FLAG } from "../../src/js/cells.js";
import { CommandLine, indexAtCell } from "../../src/js/command-line.js";
import { layoutCommandLine } from "../../src/js/line-layout.js";

const run = (col, text, flags = 0) => [col, text, -1, -2, flags, -1];
const suggested = (col, text, flags = 0) => run(col, text, flags | FLAG.SUGGESTION);

test("the line is laid out from the prompt, packed into runs like the grid's", () => {
  assert.deepEqual(layoutCommandLine("ls -la", 6, 2, 80), {
    rows: [[run(2, "ls -la")]],
    cursor: [0, 8],
    height: 1,
  });
  // Wide characters and characters with marks are runs of their own.
  assert.deepEqual(layoutCommandLine("a世éb", 1, 0, 80).rows, [
    [run(0, "a"), run(1, "世", FLAG.WIDE), run(3, "é"), run(4, "b")],
  ]);
  assert.deepEqual(layoutCommandLine("a世éb", 1, 0, 80).cursor, [0, 1]);
  assert.deepEqual(layoutCommandLine("a世éb", 2, 0, 80).cursor, [0, 3]);
  assert.deepEqual(layoutCommandLine("a世éb", 5, 0, 80).cursor, [0, 5]);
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
  assert.deepEqual(layoutCommandLine("e", 1, 0, 80, "́").rows, [[run(0, "e"), suggested(1, "́")]]);
});

test("an invisible character takes a cell of its own, so its mark shows (SCL-24)", () => {
  // A zero-width one too; the cursor counts it.
  const line = new CommandLine("a​b");
  const layout = layoutCommandLine(line.text, line.cursor, 0, 80, "", Infinity, line.styles);
  assert.deepEqual(layout.rows, [[run(0, "a"), run(1, "​", FLAG.INVISIBLE), run(2, "b")]]);
  assert.deepEqual(layout.cursor, [0, 3]);
  const nbsp = new CommandLine("ls -l");
  assert.deepEqual(layoutCommandLine(nbsp.text, 0, 0, 80, "", Infinity, nbsp.styles).rows, [
    [run(0, "ls"), run(2, " ", FLAG.INVISIBLE), run(3, "-l")],
  ]);
});

/** The cell where the layout draws the cursor for `cursor` in `text`. */
function cursorCell(text, cursor, col, cols) {
  const styles = new CommandLine(text).styles;
  return layoutCommandLine(text, cursor, col, cols, "", Infinity, styles).cursor;
}

/** Where `indexAtCell` finds the place the layout draws the cursor for `cursor` in `text`. */
function roundTrip(text, cursor, col, cols) {
  const [row, column] = cursorCell(text, cursor, col, cols);
  return indexAtCell(text, col, cols, row, column);
}

/** The places between characters as the user sees them, where the cursor can be. */
function boundaries(text) {
  const segments = [...new Intl.Segmenter(undefined, { granularity: "grapheme" }).segment(text)];
  return [...segments.map(({ index }) => index), text.length];
}

test("every place a click finds is where the layout draws the cursor", () => {
  for (const [text, col, cols] of [
    ["git checkout main", 7, 12],
    ["a世界b\n\tc d", 3, 6],
    ["x​y z", 0, 80],
    ["abcd世ef", 5, 10],
  ]) {
    for (let cursor = 0; cursor <= text.length; cursor++) {
      if (cursor > 0 && cursor < text.length && /[\udc00-\udfff]/.test(text[cursor])) continue;
      assert.equal(roundTrip(text, cursor, col, cols), cursor, `${JSON.stringify(text)} at ${cursor}`);
    }
  }
});

test("a click on the cell the layout puts the cursor in finds that cursor, for any line", () => {
  // Lines made at random from pieces that lay out differently, the same ones on every run.
  const pieces = ["a", "b", " ", "-", "/", "世", "界", "\t", "\n", "e\u0301", "\u200b", "\u00a0", "─", "👍"];
  let seed = 23;
  const next = (n) => {
    seed = (seed * 1103515245 + 12345) % 2 ** 31;
    return seed % n;
  };
  let exact = 0;
  for (let i = 0; i < 300; i++) {
    const text = Array.from({ length: 1 + next(24) }, () => pieces[next(pieces.length)]).join("");
    const cols = 2 + next(12);
    const col = next(cols);
    const places = boundaries(text);
    const cells = places.map((cursor) => String(cursorCell(text, cursor, col, cols)));
    for (const [i, cursor] of places.entries()) {
      const found = roundTrip(text, cursor, col, cols);
      const where = `${JSON.stringify(text)} from ${col} of ${cols} at ${cursor}`;
      // The end of a full row and the start of the line after it are drawn in the same cell, the
      // first of the next row; a click there finds the first of them.
      if (cells.indexOf(cells[i]) !== i) {
        assert.equal(String(cursorCell(text, found, col, cols)), cells[i], where);
        continue;
      }
      assert.equal(found, cursor, where);
      exact++;
    }
  }
  assert.ok(exact > 1000, `${exact} cursors found exactly`);
});
