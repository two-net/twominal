// Mouse input: which cell the pointer is over (TERM-09), and mouse reports for programs that
// track the mouse (TERM-03). Pure functions; main.js routes the events.

/** Mouse-related mode bits of a frame (term_core::mode). */
export const MOUSE = {
  CLICK: 1 << 6,
  DRAG: 1 << 7,
  MOTION: 1 << 8,
  SGR: 1 << 9,
  UTF8: 1 << 10,
  ALTERNATE_SCROLL: 1 << 11,
};
export const MOUSE_TRACKING = MOUSE.CLICK | MOUSE.DRAG | MOUSE.MOTION;

/** Report button numbers. */
export const BUTTON = { LEFT: 0, MIDDLE: 1, RIGHT: 2, NONE: 3, WHEEL_UP: 0, WHEEL_DOWN: 1, WHEEL_LEFT: 2, WHEEL_RIGHT: 3 };

/**
 * The cell under a point given relative to the grid's top-left corner.
 *
 * `shift` is how many rows overlays have moved the content up. `row` and `col` are clamped to
 * the grid; `right` says the point is in the right half of the cell (or past the last column), so
 * a drag selects a cell once the pointer crosses its middle; `above` and `below` say the point is
 * outside the grid, for scrolling while dragging.
 *
 * @param {number} x
 * @param {number} y
 * @param {{ cell: {width: number, height: number}, grid: {cols: number, rows: number}, shift?: number }} geometry
 */
export function cellAt(x, y, { cell, grid, shift = 0 }) {
  const exactCol = x / cell.width;
  const exactRow = y / cell.height + shift;
  const col = clamp(Math.floor(exactCol), 0, grid.cols - 1);
  const row = clamp(Math.floor(exactRow), 0, grid.rows - 1);
  const right = exactCol >= grid.cols || (exactCol >= 0 && exactCol - Math.floor(exactCol) >= 0.5);
  return { row, col, right, above: exactRow < 0, below: exactRow >= grid.rows };
}

/** What a press selects: ⌥ a rectangle, else characters, words or lines by click count. */
export function selectionKind(clicks, alt) {
  if (alt) return "block";
  if (clicks >= 3) return "line";
  if (clicks === 2) return "word";
  return "chars";
}

/** Whether the program wants mouse events, rather than the mouse selecting text. */
export function tracksMouse(mode) {
  return Boolean(mode & MOUSE_TRACKING);
}

/**
 * Whether the program wants this action reported. Motion is reported with a button down in
 * mode 1002, and always in mode 1003.
 *
 * @param {"press"|"release"|"move"|"wheel"} action
 */
export function wantsReport(action, mode, buttonDown = false) {
  if (!tracksMouse(mode)) return false;
  if (action !== "move") return true;
  return Boolean(mode & MOUSE.MOTION) || (Boolean(mode & MOUSE.DRAG) && buttonDown);
}

/**
 * Encodes a mouse report as bytes, or returns null when the position cannot be expressed.
 *
 * `button` is 0–2 for left, middle and right; for "move" the held button or 3 for none; for
 * "wheel" 0–3 for up, down, left and right. Positions are 0-based cells.
 *
 * @param {{action: "press"|"release"|"move"|"wheel", button: number, row: number, col: number,
 *          shift?: boolean, alt?: boolean, ctrl?: boolean}} event
 * @param {number} mode
 * @returns {number[] | null}
 */
export function encodeMouse(event, mode) {
  const sgr = Boolean(mode & MOUSE.SGR);
  let code = {
    press: event.button,
    // The legacy encodings cannot say which button was released.
    release: sgr ? event.button : 3,
    move: 32 + event.button,
    wheel: 64 + event.button,
  }[event.action];
  if (code === undefined) return null;
  if (event.shift) code += 4;
  if (event.alt) code += 8;
  if (event.ctrl) code += 16;

  const x = event.col + 1;
  const y = event.row + 1;
  if (sgr) return utf8(`\x1b[<${code};${x};${y}${event.action === "release" ? "m" : "M"}`);
  if (mode & MOUSE.UTF8) {
    // Each value is a character, so positions reach 2015.
    if (x > 2015 || y > 2015) return null;
    return utf8("\x1b[M" + String.fromCodePoint(32 + code, 32 + x, 32 + y));
  }
  // One byte per value, so positions stop at 223.
  if (x > 223 || y > 223) return null;
  return [0x1b, 0x5b, 0x4d, 32 + code, 32 + x, 32 + y];
}

const encoder = new TextEncoder();

function utf8(text) {
  return Array.from(encoder.encode(text));
}

function clamp(value, min, max) {
  return Math.max(min, Math.min(max, value));
}
