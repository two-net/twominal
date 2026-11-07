import assert from "node:assert/strict";
import { test } from "node:test";

import { glyphPaths, glyphShapes, isGlyph, lineWidths } from "../../src/js/glyphs.js";

const CELL = { width: 8, height: 18 };
const range = (from, to) => Array.from({ length: to - from + 1 }, (_, i) => String.fromCharCode(from + i));
const ALL = [...range(0x2500, 0x259f), ...range(0xe0b0, 0xe0b3)];

/** The rects of a glyph made of rects only. */
function rects(ch, cell = CELL) {
  const shapes = glyphShapes(ch, cell);
  assert.ok(shapes.every((shape) => "x" in shape), `${ch} is rects`);
  return shapes;
}

/** Whether the rects cover point (x, y). */
function covers(shapes, x, y) {
  return shapes.some((r) => x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.y + r.h);
}

test("Twominal draws box drawing, block elements and Powerline separators", () => {
  for (const ch of ALL) assert.ok(isGlyph(ch), ch);
  for (const ch of ["a", "─x", "", "→", "", "", undefined]) assert.equal(isGlyph(ch), false, ch);
});

test("every one of them has a drawing at any cell size", () => {
  for (const cell of [CELL, { width: 7.62, height: 15.5 }, { width: 43.4, height: 130 }]) {
    for (const ch of ALL) {
      const shapes = glyphShapes(ch, cell);
      assert.ok(shapes.length > 0, `U+${ch.charCodeAt(0).toString(16)}`);
      for (const shape of shapes) {
        const numbers = "x" in shape ? [shape.x, shape.y, shape.w, shape.h] : shape.path.flat().filter(Number.isFinite);
        assert.ok(numbers.every(Number.isFinite), `U+${ch.charCodeAt(0).toString(16)} is finite`);
      }
    }
  }
  assert.deepEqual(glyphShapes("a", CELL), []);
});

test("lines reach the edges they point to, so neighbours join at any line height", () => {
  const { width: w, height: h } = CELL;
  const vertical = rects("│");
  assert.ok(covers(vertical, w / 2, 0) && covers(vertical, w / 2, h), "│ spans the full height");
  const horizontal = rects("─");
  assert.ok(covers(horizontal, 0, h / 2) && covers(horizontal, w, h / 2), "─ spans the full width");

  const cross = rects("┼");
  for (const [x, y] of [[w / 2, 0], [w, h / 2], [w / 2, h], [0, h / 2]]) assert.ok(covers(cross, x, y), `┼ at ${x},${y}`);

  const corner = rects("┌");
  assert.ok(covers(corner, w, h / 2) && covers(corner, w / 2, h), "┌ goes right and down");
  assert.ok(!covers(corner, 0, h / 2) && !covers(corner, w / 2, 0), "and nowhere else");
  // The corner is filled where the two arms meet.
  assert.ok(covers(corner, w / 2 - 0.4, h / 2), "┌ has no notch");

  const half = rects("╴");
  assert.ok(covers(half, 0, h / 2) && !covers(half, w, h / 2), "╴ goes left only");
});

test("heavy lines are twice as thick as light ones, and the heavy arm of a mixed line too", () => {
  const { light, heavy } = lineWidths(CELL);
  assert.equal(heavy, 2 * light);
  assert.deepEqual(rects("━").map((r) => r.h), [heavy, heavy]);
  const mixed = rects("┍");
  assert.ok(mixed.some((r) => r.h === heavy), "right arm heavy");
  assert.ok(mixed.some((r) => r.w === light), "down arm light");
  assert.equal(lineWidths({ width: 43, height: 100 }).light, 5, "lines grow with the cell");
});

test("double lines are two light lines that reach the edges", () => {
  const { light } = lineWidths(CELL);
  const double = rects("═");
  assert.equal(double.length, 2);
  for (const line of double) {
    assert.equal(line.h, light);
    assert.ok(line.x === 0 && line.x + line.w === CELL.width);
  }
  assert.ok(double[1].y - double[0].y >= 2 * light, "with a gap between them");
  const corner = rects("╔");
  assert.ok(covers(corner, CELL.width, double[0].y) && covers(corner, CELL.width, double[1].y), "╔ meets ═");
});

test("blocks fill exact parts of the cell, and shades are see-through", () => {
  const { width: w, height: h } = CELL;
  assert.deepEqual(rects("█"), [{ x: 0, y: 0, w, h }]);
  assert.deepEqual(rects("▀"), [{ x: 0, y: 0, w, h: h / 2 }]);
  assert.deepEqual(rects("▄"), [{ x: 0, y: h / 2, w, h: h / 2 }]);
  assert.deepEqual(rects("▌"), [{ x: 0, y: 0, w: w / 2, h }]);
  assert.deepEqual(rects("▐"), [{ x: w / 2, y: 0, w: w / 2, h }]);
  assert.deepEqual(rects("▏"), [{ x: 0, y: 0, w: w / 8, h }]);
  assert.deepEqual(
    ["░", "▒", "▓"].map((ch) => rects(ch)[0].opacity),
    [0.25, 0.5, 0.75],
  );
  assert.equal(rects("▚").length, 2, "two quadrants");
  // Eighths fall on whole pixels.
  assert.ok(rects("▂", { width: 8, height: 15 }).every((r) => Number.isInteger(r.y)));
});

test("Powerline separators fill the cell's full height", () => {
  const [triangle] = glyphShapes("", CELL);
  assert.deepEqual(triangle.path, [["M", 0, 0], ["L", 8, 9], ["L", 0, 18], ["Z"]]);
  assert.equal(triangle.stroke, undefined, "filled");
  assert.ok(glyphShapes("", CELL)[0].stroke > 0, "the thin one is a line");
});

test("a run's paths place each character in its own cell", () => {
  const [line] = glyphPaths("──", CELL);
  assert.match(line.d, /^M0 \d+(\.\d+)?h/);
  assert.match(line.d, /M8 /, "the second cell starts one cell to the right");
  const shade = glyphPaths("█▒", CELL);
  assert.deepEqual(
    shade.map((path) => path.opacity),
    [undefined, 0.5],
    "solid and shaded fills are drawn apart",
  );
  const arcs = glyphPaths("╭╮", CELL);
  assert.equal(arcs.length, 1);
  assert.equal(arcs[0].stroke, lineWidths(CELL).light);
  assert.match(arcs[0].d, /M8 /, "the second arc moved right");
  assert.equal(glyphPaths("──", CELL), glyphPaths("──", CELL), "cached");
});
