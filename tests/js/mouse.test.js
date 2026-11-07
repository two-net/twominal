import assert from "node:assert/strict";
import { test } from "node:test";

import { BUTTON, MOUSE, cellAt, encodeMouse, selectionKind, wantsReport } from "../../src/js/mouse.js";

const geometry = { cell: { width: 8, height: 16 }, grid: { cols: 80, rows: 24 } };
const text = (bytes) => String.fromCharCode(...bytes);

test("points map to cells, with the half of the cell and the edges", () => {
  assert.deepEqual(cellAt(0, 0, geometry), { row: 0, col: 0, right: false, above: false, below: false });
  assert.deepEqual(cellAt(13, 40, geometry), { row: 2, col: 1, right: true, above: false, below: false });
  // Past the right edge is the right half of the last cell; past the bottom is clamped and below.
  assert.deepEqual(cellAt(9999, 9999, geometry), { row: 23, col: 79, right: true, above: false, below: true });
  assert.deepEqual(cellAt(-5, -1, geometry), { row: 0, col: 0, right: false, above: true, below: false });
});

test("overlays that move the content up move the cells too", () => {
  assert.equal(cellAt(0, 0, { ...geometry, shift: 3 }).row, 3);
});

test("clicks choose characters, words or lines; option chooses a rectangle", () => {
  assert.equal(selectionKind(1, false), "chars");
  assert.equal(selectionKind(2, false), "word");
  assert.equal(selectionKind(3, false), "line");
  assert.equal(selectionKind(4, false), "line");
  assert.equal(selectionKind(2, true), "block");
});

test("programs get the mouse events their mode asks for", () => {
  assert.equal(wantsReport("press", 0), false, "no tracking: the mouse selects");
  assert.equal(wantsReport("press", MOUSE.CLICK), true);
  assert.equal(wantsReport("move", MOUSE.CLICK, true), false);
  assert.equal(wantsReport("move", MOUSE.CLICK | MOUSE.DRAG, true), true);
  assert.equal(wantsReport("move", MOUSE.CLICK | MOUSE.DRAG, false), false);
  assert.equal(wantsReport("move", MOUSE.CLICK | MOUSE.MOTION, false), true);
  assert.equal(wantsReport("wheel", MOUSE.CLICK), true);
});

test("SGR reports say which button was released and reach any column", () => {
  const sgr = MOUSE.CLICK | MOUSE.SGR;
  const at = { row: 4, col: 299 };
  assert.equal(text(encodeMouse({ action: "press", button: BUTTON.LEFT, ...at }, sgr)), "\x1b[<0;300;5M");
  assert.equal(text(encodeMouse({ action: "release", button: BUTTON.RIGHT, ...at }, sgr)), "\x1b[<2;300;5m");
  assert.equal(text(encodeMouse({ action: "move", button: BUTTON.LEFT, ...at }, sgr)), "\x1b[<32;300;5M");
  assert.equal(text(encodeMouse({ action: "move", button: BUTTON.NONE, ...at }, sgr)), "\x1b[<35;300;5M");
  assert.equal(text(encodeMouse({ action: "wheel", button: BUTTON.WHEEL_DOWN, ...at }, sgr)), "\x1b[<65;300;5M");
  assert.equal(
    text(encodeMouse({ action: "press", button: BUTTON.MIDDLE, ...at, shift: true, alt: true, ctrl: true }, sgr)),
    "\x1b[<29;300;5M",
  );
});

test("legacy reports use one byte per value and cannot go past column 223", () => {
  const press = { action: "press", button: BUTTON.LEFT, row: 0, col: 0 };
  assert.deepEqual(encodeMouse(press, MOUSE.CLICK), [0x1b, 0x5b, 0x4d, 32, 33, 33]);
  assert.deepEqual(encodeMouse({ ...press, col: 200 }, MOUSE.CLICK).slice(3), [32, 233, 33], "raw bytes, not UTF-8");
  assert.deepEqual(encodeMouse({ ...press, action: "release", button: BUTTON.RIGHT }, MOUSE.CLICK)[3], 35);
  assert.equal(encodeMouse({ ...press, col: 223 }, MOUSE.CLICK), null);
});

test("UTF-8 reports encode positions as characters", () => {
  const bytes = encodeMouse({ action: "press", button: BUTTON.LEFT, row: 0, col: 299 }, MOUSE.CLICK | MOUSE.UTF8);
  assert.equal(new TextDecoder().decode(new Uint8Array(bytes)), "\x1b[M " + String.fromCodePoint(332) + "!");
});
