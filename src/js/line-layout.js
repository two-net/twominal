// Laying out the smart command line on the grid (Renderer, §6). The line is drawn over the shell's
// empty line cell by cell as the terminal would draw it (TERM-06), in runs packed as the Terminal
// Core packs them, so ligatures and the characters Twominal draws itself look as they do in output
// (FNT-09). command-line.js finds where a click falls by the same rules (`indexAtCell`).
//
// Interface: layoutCommandLine, packRuns.

import { charWidth } from "./cell-width.js";
import { FLAG, PLAIN, TAB_STOP } from "./cells.js";

/**
 * Lays out `text` from column `col` of a grid `cols` wide, cell by cell as the terminal would draw
 * the shell's line (TERM-06), with runs packed as the Terminal Core packs them, so ligatures and
 * the characters Twominal draws itself look as in output (FNT-09). Long lines wrap; a newline
 * starts a row at column 0; tabs go to the next tab stop.
 *
 * `suggestion` follows the text in runs of its own, flagged `FLAG.SUGGESTION`, for no more than
 * `maxRows` rows in all, so it never runs past the view.
 *
 * `styles` gives the look of the text's characters by index, as `CommandLine.styles` does: runs
 * join only characters that look alike. An invisible character takes a cell of its own, even
 * one of no width, so its mark shows (SCL-24).
 *
 * @returns {{rows: Array<Array<[number, string, number, number, number, number]>>, cursor: [number, number], height: number}}
 *   `rows[i]` is the runs of the i-th row from the first, in the grid's columns; `cursor` is the
 *   cell of index `cursor` in `text`, as `[row, col]` from the first row; `height` counts the
 *   text's rows, the cursor's included. Rows past it hold only the suggestion.
 */
export function layoutCommandLine(text, cursor, col, cols, suggestion = "", maxRows = Infinity, styles = []) {
  cols = Math.max(1, cols);
  /** Cells by row: `{col, text, wide, suggested, style}`. */
  const cells = [[]];
  let row = 0;
  let at = Math.min(col, cols);
  let found = null;
  let suggested = false;
  const here = () => (at >= cols ? [row + 1, 0] : [row, at]);
  const newRow = () => {
    row++;
    at = 0;
    cells.push([]);
  };
  const place = (char, width, style) => {
    if (at + width > cols) newRow();
    cells[row].push({ col: at, text: char, wide: width === 2, suggested, style });
    at += width;
  };
  const lay = (char, style) => {
    if (char === "\n") {
      newRow();
      return;
    }
    if (char === "\t") {
      if (at >= cols) newRow();
      for (let n = TAB_STOP - (at % TAB_STOP); n > 0 && at < cols; n--) place(" ", 1, style);
      return;
    }
    const width = charWidth(char.codePointAt(0));
    if (width < 0) return;
    const last = cells[row].at(-1);
    // A mark joins the character before it, but never across into the suggestion.
    if (width === 0 && style?.flags & FLAG.INVISIBLE) place(char, 1, style);
    else if (width === 0 && last && last.suggested === suggested) last.text += char;
    else place(char, Math.max(width, 1), style);
  };

  let index = 0;
  for (const char of text) {
    if (index === cursor) found = here();
    lay(char, styles[index]);
    index += char.length;
  }
  if (found === null) found = here();
  const height = Math.max(cells.length, found[0] + 1);

  // The suggestion may fill the cursor's row, but adds rows only while the view has them.
  const limit = Math.max(maxRows, height);
  suggested = true;
  for (const char of suggestion) {
    lay(char);
    if (cells.length > limit) break;
  }
  cells.length = Math.min(cells.length, limit);

  const rows = cells.map(packRuns);
  return { rows, cursor: found, height };
}

/**
 * Joins plain cells that look alike into runs, as the Terminal Core sends them.
 *
 * @param {{col: number, text: string, wide: boolean, suggested: boolean, style?: {fg?: number|string, bg?: number|string, flags?: number}}[]} cells
 */
export function packRuns(cells) {
  const runs = [];
  let open = null;
  for (const cell of cells) {
    const plain = !cell.wide && PLAIN.test(cell.text);
    const { fg = -1, bg = -2, flags: styled = 0 } = cell.style ?? {};
    const flags = (cell.wide ? FLAG.WIDE : 0) | (cell.suggested ? FLAG.SUGGESTION : 0) | styled;
    const alike = open && open[2] === fg && open[3] === bg && open[4] === flags;
    if (plain && alike && open[0] + open[1].length === cell.col) {
      open[1] += cell.text;
      continue;
    }
    const run = [cell.col, cell.text, fg, bg, flags, -1];
    runs.push(run);
    open = plain ? run : null;
  }
  return runs;
}
