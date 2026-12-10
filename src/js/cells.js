// Terminal Core, as the page knows it (§6, ARC-02): what a frame's cells and runs mean. Frames are
// plain data from the backend's Terminal Core; these are the flags and rules they are written in,
// so the Renderer, the smart command line and screen readers read them alike. Plain data and pure
// functions, with no window.
//
// Interface: FLAG, PLAIN, TAB_STOP, runCells.

/**
 * A run's style flags. Bits 0–11 are the Terminal Core's own. It never sets those from 16 up,
 * which the page uses to mark text it draws over the grid.
 */
export const FLAG = {
  BOLD: 1,
  DIM: 1 << 1,
  ITALIC: 1 << 2,
  UNDERLINE: 1 << 3,
  DOUBLE_UNDERLINE: 1 << 4,
  CURLY_UNDERLINE: 1 << 5,
  DOTTED_UNDERLINE: 1 << 6,
  DASHED_UNDERLINE: 1 << 7,
  STRIKEOUT: 1 << 8,
  INVERSE: 1 << 9,
  HIDDEN: 1 << 10,
  WIDE: 1 << 11,
  /** The smart command line's suggestion (SCL-10). */
  SUGGESTION: 1 << 16,
  /** An invisible or look-alike character on the smart command line (SCL-24). */
  INVISIBLE: 1 << 17,
};

/**
 * Text the Terminal Core puts several characters of in one run, a cell each. Anything else is a
 * run of its own: one cell, or two when wide.
 */
export const PLAIN = /^[\x20-\x7e─-▟]*$/;

/** Columns between tab stops (TERM-06). */
export const TAB_STOP = 8;

/** How many cells a run covers. */
export function runCells([, text, , , flags]) {
  if (flags & FLAG.WIDE) return 2;
  return PLAIN.test(text) ? text.length : 1;
}
