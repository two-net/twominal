// Terminal view: draws one session's frames. Frames are plain data from the Terminal Core and
// are only ever written with textContent and CSSOM, never parsed as HTML.
//
// All terminal text is drawn by `drawRun`, so ligatures (FNT-03 – FNT-08) and the characters
// Twominal draws itself (FNT-10) look the same wherever it appears: program output, the smart
// command line (FNT-09) and the Font dialog's preview.
//
// Interface: TerminalView, drawRun, measureCell, fitGrid, MODE, rowText, cssColor, restartBlink,
// and the pure helpers its tests use: splitRunsAt, runPieces, spanRects, cursorScales, glide,
// firstContent, nextFocus, exitMessage, failureReason, failureTitle.

import { FLAG, runCells } from "./cells.js";
import { isGlyph, glyphPaths } from "./glyphs.js";
import { layoutCommandLine } from "./line-layout.js";
import { FADE_IN, MOTION, motionLevel, now, play, whenFinished } from "./motion.js";

const SVG = "http://www.w3.org/2000/svg";

const FG = -1;
const BG = -2;
const RGB = 0x1000000;

const ANY_UNDERLINE =
  FLAG.UNDERLINE | FLAG.DOUBLE_UNDERLINE | FLAG.CURLY_UNDERLINE | FLAG.DOTTED_UNDERLINE | FLAG.DASHED_UNDERLINE;

export const MODE = {
  APP_CURSOR: 1,
  BRACKETED_PASTE: 1 << 1,
  ALT_SCREEN: 1 << 2,
  SHOW_CURSOR: 1 << 3,
  APP_KEYPAD: 1 << 4,
  FOCUS_IN_OUT: 1 << 5,
  KITTY_DISAMBIGUATE: 1 << 12,
};

const CURSOR_SHAPES = ["block", "underline", "beam", "hollow"];

/**
 * CSS for a colour from a frame: theme variables for defaults and the 16 colours, else RGB. The
 * smart command line also names theme colours, such as `"syntax-error"`.
 */
export function cssColor(color) {
  if (typeof color === "string") return `var(--${color})`;
  if (color === FG) return "var(--term-fg)";
  if (color === BG) return "var(--term-bg)";
  if (color >= RGB) return "#" + (color & 0xffffff).toString(16).padStart(6, "0");
  if (color < 16) return `var(--ansi-${color})`;
  if (color < 232) {
    const index = color - 16;
    const level = (step) => (step === 0 ? 0 : 55 + step * 40);
    return rgb(level(Math.floor(index / 36)), level(Math.floor(index / 6) % 6), level(index % 6));
  }
  const gray = 8 + (color - 232) * 10;
  return rgb(gray, gray, gray);
}

function rgb(r, g, b) {
  return "#" + [r, g, b].map((value) => value.toString(16).padStart(2, "0")).join("");
}

/**
 * `runs` with the run under cell `col` cut into the characters before it, the one on it and
 * those after it, so a ligature the cursor is inside is drawn as separate characters (FNT-08).
 * Text that forms no ligature looks the same either way. Runs of one cell are left whole.
 */
export function splitRunsAt(runs, col) {
  const index = runs?.findIndex((run) => col >= run[0] && col < run[0] + runCells(run)) ?? -1;
  if (index < 0) return runs;
  const run = runs[index];
  if (runCells(run) < 2 || run[4] & FLAG.WIDE) return runs;
  const [start, text, ...style] = run;
  const at = col - start;
  const parts = [
    [start, text.slice(0, at)],
    [col, text[at]],
    [col + 1, text.slice(at + 1)],
  ].filter(([, part]) => part);
  return [...runs.slice(0, index), ...parts.map(([from, part]) => [from, part, ...style]), ...runs.slice(index + 1)];
}

/**
 * A run's text in pieces that are drawn alike: `[col, text, glyph]`, where `glyph` marks
 * characters Twominal draws itself (FNT-10) and the rest is text for the font.
 *
 * @returns {[number, string, boolean][]}
 */
export function runPieces(run) {
  const [col, text, , , flags] = run;
  if (flags & FLAG.WIDE || runCells(run) !== text.length) return [[col, text, false]];
  const pieces = [];
  for (let i = 0; i < text.length; i++) {
    const glyph = isGlyph(text[i]);
    const last = pieces.at(-1);
    if (last && last[2] === glyph) last[1] += text[i];
    else pieces.push([col + i, text[i], glyph]);
  }
  return pieces;
}

/**
 * The rectangles of a span of cells, `[startRow, startCol, endRow, endCol, block]` with both
 * ends included, on a grid `cols` wide. A block covers the same columns on every row; otherwise
 * the span runs like text.
 *
 * @returns {{row: number, col: number, rows: number, cols: number}[]}
 */
export function spanRects([startRow, startCol, endRow, endCol, block], cols) {
  if (block) {
    const left = Math.min(startCol, endCol);
    return [{ row: startRow, col: left, rows: endRow - startRow + 1, cols: Math.abs(endCol - startCol) + 1 }];
  }
  if (startRow === endRow) return [{ row: startRow, col: startCol, rows: 1, cols: endCol - startCol + 1 }];
  const rects = [{ row: startRow, col: startCol, rows: 1, cols: cols - startCol }];
  if (endRow - startRow > 1) rects.push({ row: startRow + 1, col: 0, rows: endRow - startRow - 1, cols });
  rects.push({ row: endRow, col: 0, rows: 1, cols: endCol + 1 });
  return rects;
}

/** What the exit banner says (TERM-14). `code` is null when a signal ended the shell. */
export function exitMessage(code) {
  if (code === null || code === undefined) return "The shell was terminated.";
  return code === 0 ? "The shell exited." : `The shell exited with status ${code}.`;
}

/**
 * Why the shell didn't start (SPL-09): the error from starting it, or how it ended before it
 * was ready. Or why a tab's session stopped: Twominal ran into a problem of its own (REL-02).
 *
 * @param {{error: string} | {code: number|null} | {failed: true}} cause
 */
export function failureReason(cause) {
  if (cause.failed) {
    return "This tab’s session stopped because Twominal ran into a problem. A report was kept on this computer.";
  }
  if ("error" in cause) return String(cause.error);
  if (cause.code === null || cause.code === undefined) return "The shell was terminated while starting.";
  if (cause.code === 0) return "The shell exited while starting.";
  return `The shell exited with status ${cause.code} while starting.`;
}

/** The heading of the error view for `cause`, as `failureReason` takes it. */
export function failureTitle(cause) {
  return cause.failed ? "This tab stopped" : "The shell didn’t start";
}

/**
 * Where Tab (or ⇧Tab, `back`) moves focus among `count` controls from the one at `index`, going
 * round at either end; from none, to the first or last. Null when there are none.
 */
export function nextFocus(index, count, back = false) {
  if (count <= 0) return null;
  if (index < 0) return back ? count - 1 : 0;
  return (index + (back ? count - 1 : 1)) % count;
}

/** The text of a row of runs, with blank cells as spaces and trailing blanks trimmed. */
export function rowText(runs) {
  let text = "";
  let end = 0;
  for (const run of runs ?? []) {
    text += " ".repeat(Math.max(0, run[0] - end)) + run[1];
    end = run[0] + runCells(run);
  }
  return text.trimEnd();
}

/**
 * How a full-cell cursor shrinks into a bar 2 px wide or an underline 2 px tall, as scale
 * factors, so a shape change can animate as a transform (ANI-01).
 *
 * @param {{width: number, height: number}} cell
 */
export function cursorScales(cell) {
  const scale = (size) => (size > 0 ? Math.min(1, 2 / size) : 1);
  return { beamX: scale(cell.width), underlineY: scale(cell.height) };
}

/**
 * How the cursor moves from `previous` to `next` (`[row, col, …]`), for the smooth cursor
 * (ANI-07): where it starts relative to where it lands, in cells, and the trail it leaves along a
 * row. Null when it doesn't move.
 *
 * @returns {{dx: number, dy: number, trail: {row: number, col: number, cols: number, toRight: boolean} | null} | null}
 */
export function glide(previous, next) {
  if (!previous || !next) return null;
  const [prevRow, prevCol] = previous;
  const [row, col] = next;
  if (row === prevRow && col === prevCol) return null;
  const trail =
    row === prevRow ? { row, col: Math.min(col, prevCol), cols: Math.abs(col - prevCol) + 1, toRight: col > prevCol } : null;
  return { dx: prevCol - col, dy: prevRow - row, trail };
}

/** Measures one terminal cell in the current font, rounded to device pixels vertically. */
export function measureCell(container) {
  const probe = document.createElement("div");
  probe.className = "terminal";
  probe.style.visibility = "hidden";
  const sample = document.createElement("span");
  // An inline-block is as tall as its line height; an inline span only as tall as the font.
  sample.style.display = "inline-block";
  sample.style.lineHeight = "var(--term-line-height)";
  sample.style.whiteSpace = "pre";
  sample.textContent = "M".repeat(80);
  probe.append(sample);
  container.append(probe);
  const rect = sample.getBoundingClientRect();
  probe.remove();

  const ratio = window.devicePixelRatio || 1;
  const cell = { width: rect.width / 80, height: Math.round(rect.height * ratio) / ratio };
  const root = document.documentElement.style;
  root.setProperty("--cell-w", `${cell.width}px`);
  root.setProperty("--cell-h", `${cell.height}px`);
  const { beamX, underlineY } = cursorScales(cell);
  root.setProperty("--cursor-beam-x", String(beamX));
  root.setProperty("--cursor-underline-y", String(underlineY));
  return cell;
}

/** How many cells fit in `container`: two columns at least, as the terminal has (REL-01). */
export function fitGrid(container, cell) {
  const rect = container.getBoundingClientRect();
  return {
    cols: Math.max(2, Math.floor(rect.width / cell.width)),
    rows: Math.max(1, Math.floor(rect.height / cell.height)),
  };
}

/**
 * Starts the cursor's blink over, lit, if it blinks now. Asking for its animations brings the
 * style up to date, which drawing the frame does anyway, but not the layout.
 */
export function restartBlink(element) {
  for (const animation of element.getAnimations?.() ?? []) {
    if (animation.animationName === "cursor-blink") animation.currentTime = 0;
  }
}

export class TerminalView {
  /**
   * @param {HTMLElement} parent
   * @param {{ smoothCursor?: () => boolean, splitLigatures?: () => boolean, cell?: () => {width: number, height: number} }} options
   *   `smoothCursor`: whether the Smooth Cursor Motion setting is on (ANI-07).
   *   `splitLigatures`: whether a ligature under the cursor is drawn as separate characters
   *   (FNT-08). `cell`: the size of a cell, for the characters Twominal draws itself (FNT-10).
   */
  constructor(parent, { smoothCursor = () => false, splitLigatures = () => false, cell = () => DEFAULT_CELL } = {}) {
    this.smoothCursor = smoothCursor;
    this.splitLigatures = splitLigatures;
    this.cell = cell;
    this.element = document.createElement("div");
    this.element.className = "terminal";
    this.grid = document.createElement("div");
    this.grid.className = "grid";
    // The lines just above and below the view, shown while it is scrolled by part of a line.
    this.edges = { above: edgeRow(-1), below: edgeRow(0) };
    // Selection, Find matches and the hovered link, drawn over the text.
    this.marks = document.createElement("div");
    this.marks.className = "marks";
    // The cursor is a bar that scales into each shape, so shape changes animate (ANI-01), with
    // the character under a block cursor drawn over it.
    this.cursorElement = document.createElement("div");
    this.cursorElement.className = "cursor";
    this.cursorElement.hidden = true;
    this.cursorShape = document.createElement("div");
    this.cursorShape.className = "cursor-shape";
    this.cursorChar = document.createElement("div");
    this.cursorChar.className = "cursor-char";
    this.cursorElement.append(this.cursorShape, this.cursorChar);
    // The smart command line, drawn over the shell's empty line (§4.6).
    this.lineElement = document.createElement("div");
    this.lineElement.className = "command-line";
    /** The whole command whose suggestion shows, and since when, for its fade (ANI-01). */
    this.shownSuggestion = null;
    this.suggestionSince = 0;
    this.grid.append(this.edges.above, this.edges.below, this.lineElement, this.marks, this.cursorElement);
    // Screen readers read the screen's text instead, a line to a row (USA-05): what is drawn is
    // hidden from them, so nothing is read twice, the cursor's character included.
    for (const drawn of [this.lineElement, this.marks, this.cursorElement]) drawn.setAttribute("aria-hidden", "true");
    this.element.append(this.grid);
    parent.append(this.element);

    this.rowElements = [];
    this.rowRuns = [];
    this.edgeRuns = { above: null, below: null };
    /** The cell `[row, col]` whose run is drawn split, under the cursor (FNT-08). */
    this.split = null;
    this.cols = 0;
    this.mode = 0;
    this.offset = 0;
    /** The cursor as drawn: the frame's, or the smart command line's while it shows. */
    this.cursor = null;
    /** The frame's own cursor, where the shell's line begins while it waits at its prompt. */
    this.frameCursor = null;
    /**
     * The smart command line's `{text, cursor, suggestion, styles}` while it shows, and how it is
     * laid out.
     */
    this.commandLine = null;
    this.lineLayout = null;
    /** The rows the command line is drawn over: `row → {start, end, runs}`, the cells it covers. */
    this.lineCovers = new Map();
    /** The shape the command line's cursor takes, such as Vim mode's (VIM-04), or null for the frame's. */
    this.lineShape = null;
    /** Copy mode's `{cursor: [row, col], …}` while it is on (VIM-10): its cursor is the one drawn. */
    this.copy = null;
    this.shift = 0;
    /** How far the view is drawn from its frame for smooth scrolling, in lines (positive: down). */
    this.pixelScroll = 0;
    /** The view easing onto a whole line as a scroll comes to rest, while it does. */
    this.settling = null;
    /** Whether the latest frame has a line above the view, and one below it. */
    this.canUp = false;
    this.canDown = false;
    /** The smooth cursor's glide in progress (ANI-07), and set when the next move must not glide. */
    this.glideAnimation = null;
    this.still = true;
    this.newOutput = false;
    this.find = null;
    this.layers = { selection: "null", matches: "[]", focused: "null", link: "null" };
    /** The "Starting shell…" indicator and the error view, while they show. */
    this.starting = null;
    this.failure = null;
  }

  show() {
    this.element.hidden = false;
    // The first frame after showing moves the cursor without a glide.
    this.still = true;
  }

  hide() {
    this.element.hidden = true;
    this.setShift(0);
    this.setPixelScroll(0);
  }

  destroy() {
    this.element.remove();
  }

  /** The row the cursor is on. */
  cursorRow() {
    return this.cursor ? this.cursor[0] : Math.max(0, this.rowElements.length - 1);
  }

  /**
   * The rows of the line being edited, `[top, bottom]`, which overlays leave in sight (UI-04):
   * those of the smart command line while it shows, else the cursor's. `bottom` may lie past
   * the last row of the view when a long command runs on below it.
   */
  editRows() {
    if (this.copy) return [this.copy.cursor[0], this.copy.cursor[0]];
    const layout = this.lineLayout;
    if (layout) return [layout.row, layout.row + layout.height - 1];
    const row = this.cursorRow();
    return [row, row];
  }

  /**
   * Shows the smart command line's text, cursor, highlighting and suggestion over the shell's
   * empty line, or takes it away with null. It is laid out again with every frame, from where
   * the shell's cursor is then. Its cursor takes `shape`, as Vim mode's mode gives it (VIM-04),
   * else the shape the shell's cursor has.
   *
   * @param {{text: string, cursor: number, suggestion?: string, suggested?: string, styles?: object[]} | null} line
   * @param {{shape?: number | null}} options
   */
  setCommandLine(line, { shape = null } = {}) {
    this.lineShape = line ? shape : null;
    const suggestion = line?.suggestion ?? "";
    if (!line?.text) this.shownSuggestion = null;
    // A new suggestion fades in; one that only gets shorter as it is typed does not (ANI-01).
    if (suggestion && line.suggested !== this.shownSuggestion) {
      this.shownSuggestion = line.suggested;
      this.suggestionSince = now();
    }
    this.commandLine = line ? { text: line.text, cursor: line.cursor, suggestion, styles: line.styles ?? [] } : null;
    this.drawCommandLine();
    this.placeCursor(this.drawnCursor());
  }

  /**
   * The cursor to draw: copy mode's, a steady block; the command line's, in its own shape or the
   * frame cursor's; or the frame's.
   */
  drawnCursor() {
    if (this.copy) return [this.copy.cursor[0], this.copy.cursor[1], 0, false];
    const layout = this.lineLayout;
    if (!layout || !this.frameCursor) return this.frameCursor;
    const [, , shape, blink] = this.frameCursor;
    return [layout.row + layout.cursor[0], layout.cursor[1], this.lineShape ?? shape, blink];
  }

  drawCommandLine() {
    const line = this.commandLine;
    const anchor = this.frameCursor;
    this.lineCovers = new Map();
    if (!line || !anchor) {
      this.lineLayout = null;
      this.lineElement.replaceChildren();
      return;
    }
    const [row, col] = anchor;
    const viewRows = this.rowElements.length - row;
    const layout = layoutCommandLine(line.text, line.cursor, col, this.cols, line.suggestion, viewRows, line.styles);
    this.lineLayout = { row, col, ...layout };
    // Like zsh, a right prompt shows until the text reaches it.
    const rightPrompt = firstContent(this.rowRuns[row], col);
    const cell = this.cell();
    const elements = [];
    for (let i = 0; i < Math.max(layout.height, layout.rows.length); i++) {
      let runs = layout.rows[i] ?? [];
      if (i === layout.cursor[0] && this.splitLigatures()) runs = splitRunsAt(runs, layout.cursor[1]);
      const start = i === 0 ? col : 0;
      const textEnd = runs.length ? runs.at(-1)[0] + runCells(runs.at(-1)) : start;
      const end = i > 0 || textEnd >= rightPrompt - 1 ? this.cols : textEnd;
      this.lineCovers.set(row + i, { start, end: Math.max(start, end), runs });
      const element = document.createElement("div");
      element.className = "row command-line-row";
      element.style.setProperty("--row", String(row + i));
      if (end > start) {
        const cover = document.createElement("div");
        cover.className = "command-line-cover";
        cover.style.left = `calc(${start} * var(--cell-w))`;
        cover.style.width = `calc(${end - start} * var(--cell-w))`;
        element.append(cover);
      }
      element.append(...runs.flatMap((run) => drawRun(run, cell)));
      elements.push(element);
    }
    // The line is drawn anew with each frame; the suggestion's fade carries on from its start.
    if (line.suggestion) {
      const age = Math.round(now() - this.suggestionSince);
      this.lineElement.style.setProperty("--suggestion-age", `${-age}ms`);
    }
    this.lineElement.replaceChildren(...elements);
  }

  /** Moves the content up by `rows` to make room for an overlay. Presentation only. */
  setShift(rows) {
    this.shift = rows;
    this.grid.style.transform = rows > 0 ? `translateY(calc(${-rows} * var(--cell-h)))` : "";
  }

  /**
   * Draws the view `lines` from where its frame puts it, positive moving the content down, for
   * smooth scrolling. Presentation only, like the shift.
   */
  setPixelScroll(lines) {
    this.pixelScroll = lines;
    this.grid.style.translate = lines ? `0 calc(${lines} * var(--cell-h))` : "";
    this.grid.classList.toggle("pixel-scrolled", lines !== 0);
  }

  /**
   * Eases the view onto its pixel scroll from `from` lines, as a scroll comes to rest, with the
   * lines beyond its edges drawn meanwhile (ANI-01). Returns the animation, or null when none
   * plays and the view is drawn where it rests already.
   */
  settle(from) {
    this.stopSettling();
    const animation = play(
      this.grid,
      { full: [{ translate: `0 ${from * this.cell().height}px` }] },
      { duration: MOTION.SETTLE_MS, easing: MOTION.EASE_OUT },
    );
    this.settling = animation;
    this.grid.classList.toggle("settling", Boolean(animation));
    return animation;
  }

  /** Stops easing the view: it is drawn where its pixel scroll puts it. */
  stopSettling() {
    this.settling?.cancel();
    this.settling = null;
    this.grid.classList.remove("settling");
  }

  /** Where the view is drawn now, in lines from its frame, including an easing in progress. */
  drawnPixelScroll(cellHeight) {
    const translate = getComputedStyle(this.grid).translate;
    const y = Number.parseFloat(translate.split(" ")[1] ?? "0");
    return Number.isFinite(y) && cellHeight > 0 ? y / cellHeight : this.pixelScroll;
  }

  /**
   * Draws a frame. `copy` is copy mode as it shows in it, or null when copy mode is off or the
   * frame is from before it began.
   */
  applyFrame(frame, copy = null) {
    // A new size means the cursor jumps rather than glides.
    if (frame.cols !== this.cols || frame.rows !== this.rowElements.length) this.still = true;
    this.cols = frame.cols;
    this.setRowCount(frame.rows);
    this.showCopy(copy);
    const previousSplit = this.split;
    this.split = this.splitCell(copy ? copy.cursor : frame.cursor);
    const drawn = new Set();
    for (const [row, runs] of frame.lines) {
      if (row >= frame.rows) continue;
      this.rowRuns[row] = runs;
      this.drawRow(row);
      drawn.add(row);
    }
    // A full frame replaces everything; rows it leaves out are empty.
    if (frame.full) {
      for (let row = 0; row < frame.rows; row++) {
        if (drawn.has(row)) continue;
        this.rowRuns[row] = null;
        this.drawRow(row);
      }
    }
    // The cursor moved: the row it left joins up again, and the row it is on splits.
    if (previousSplit?.[0] !== this.split?.[0] || previousSplit?.[1] !== this.split?.[1]) {
      for (const row of new Set([previousSplit?.[0], this.split?.[0]])) {
        if (row !== undefined && row < frame.rows && !drawn.has(row)) this.drawRow(row);
      }
    }
    this.edgeRuns = { above: frame.above ?? null, below: frame.below ?? null };
    this.drawEdges();
    this.canUp = Boolean(frame.above);
    this.canDown = Boolean(frame.below);
    this.mode = frame.mode;
    this.offset = frame.offset;
    this.newOutput = frame.newOutput;
    this.find = frame.find ?? null;
    this.frameCursor = frame.cursor;
    if (this.commandLine) this.drawCommandLine();
    this.placeCursor(this.drawnCursor());
    this.setLayer("selection", frame.selection ? [frame.selection] : null);
    this.setLayer("matches", frame.matches);
    this.setLayer("focused", frame.focused ? [frame.focused] : null);
  }

  /**
   * Shows copy mode, or ends it with null, between frames: its cursor in place of the others, and
   * a ring round the terminal, which fades in and out (ANI-01).
   */
  setCopy(copy) {
    this.showCopy(copy);
    const split = this.splitCell(copy ? copy.cursor : this.frameCursor);
    if (split?.[0] !== this.split?.[0] || split?.[1] !== this.split?.[1]) {
      const rows = new Set([this.split?.[0], split?.[0]]);
      this.split = split;
      for (const row of rows) if (row !== undefined && row < this.rowElements.length) this.drawRow(row);
    }
    this.placeCursor(this.drawnCursor());
  }

  showCopy(copy) {
    this.copy = copy;
    this.element.classList.toggle("copy-mode", Boolean(copy));
  }

  /** Underlines the link under the pointer (TERM-11), or nothing. */
  setLink(span) {
    this.setLayer("link", span ? [span] : null);
  }

  /** Redraws one kind of mark when its spans changed. */
  setLayer(kind, spans) {
    const key = JSON.stringify(spans ?? null);
    if (this.layers[kind] === key) return;
    this.layers[kind] = key;
    for (const old of this.marks.querySelectorAll(`.${kind}`)) old.remove();
    for (const span of spans ?? []) {
      for (const rect of spanRects(span, this.cols)) {
        const mark = document.createElement("div");
        mark.className = `mark ${kind}`;
        mark.style.left = `calc(${rect.col} * var(--cell-w))`;
        mark.style.top = `calc(${rect.row} * var(--cell-h))`;
        mark.style.width = `calc(${rect.cols} * var(--cell-w))`;
        mark.style.height = `calc(${rect.rows} * var(--cell-h))`;
        this.marks.append(mark);
      }
    }
  }

  setRowCount(count) {
    while (this.rowElements.length < count) {
      const row = document.createElement("div");
      row.className = "row";
      row.setAttribute("aria-hidden", "true");
      row.style.setProperty("--row", String(this.rowElements.length));
      this.grid.insertBefore(row, this.marks);
      this.rowElements.push(row);
      this.rowRuns.push(null);
    }
    while (this.rowElements.length > count) {
      this.rowElements.pop().remove();
      this.rowRuns.pop();
    }
    this.edges.below.style.setProperty("--row", String(count));
  }

  drawRow(row) {
    let runs = this.rowRuns[row] ?? [];
    if (this.split?.[0] === row) runs = splitRunsAt(runs, this.split[1]);
    const cell = this.cell();
    this.rowElements[row].replaceChildren(...runs.flatMap((run) => drawRun(run, cell)));
  }

  drawEdges() {
    const cell = this.cell();
    for (const edge of ["above", "below"]) {
      this.edges[edge].replaceChildren(...(this.edgeRuns[edge] ?? []).flatMap((run) => drawRun(run, cell)));
    }
  }

  /** The cell whose run is drawn split for `cursor`, or null (FNT-08). */
  splitCell(cursor) {
    return cursor && this.splitLigatures() ? [cursor[0], cursor[1]] : null;
  }

  /** Draws everything again, after the font or a font setting changed (FNT-12). */
  redraw() {
    this.split = this.splitCell(this.frameCursor);
    for (let row = 0; row < this.rowElements.length; row++) this.drawRow(row);
    this.drawEdges();
    this.drawCommandLine();
    if (this.cursor) fillCell(this.cursorChar, this.cellAt(this.cursor[0], this.cursor[1]).text, this.cell());
  }

  placeCursor(cursor) {
    const previous = this.cursor;
    this.cursor = cursor;
    const element = this.cursorElement;
    const still = this.still;
    this.still = false;
    if (!cursor) {
      element.hidden = true;
      return;
    }
    const [row, col, shape, blink] = cursor;
    const { text, wide } = this.cellAt(row, col);
    const moved = !previous || previous[0] !== row || previous[1] !== col;
    // The smooth cursor starts from where the cursor is drawn now, even mid-glide (ANI-07).
    const glideFrom = moved && !still && !element.hidden && this.wantsGlide() ? element.getBoundingClientRect() : null;
    element.hidden = false;
    element.className = `cursor ${CURSOR_SHAPES[shape] ?? "block"}${wide ? " wide" : ""}`;
    element.style.left = `calc(${col} * var(--cell-w))`;
    element.style.top = `calc(${row} * var(--cell-h))`;
    // A block cursor redraws the character it covers in the cursor's text colour; other shapes
    // fade it out as they shrink.
    fillCell(this.cursorChar, text, this.cell());
    // A new shape scales into place by its transition; with reduced motion it fades in instead.
    // A hollow cursor, or any cursor in a window in the background, shows only its outline.
    if (previous && previous[2] !== shape && shape !== 3 && document.body.classList.contains("window-focused")) {
      play(this.cursorShape, { reduced: FADE_IN }, { duration: MOTION.MORPH_MS, easing: MOTION.EASE_OUT });
    }
    if (glideFrom) this.glideCursor(glideFrom, previous, cursor);
    // Programs may ask for a steady cursor (TERM-03).
    if (!blink) return;
    element.classList.add("blink");
    // Restart the blink whenever the cursor moves, so it is visible while typing. Restarted in
    // place: taking the class off and on would need a layout in between, on every frame.
    if (moved) restartBlink(element);
  }

  /** Whether the smooth cursor is on and may move now: full motion only (ANI-07). */
  wantsGlide() {
    return this.smoothCursor() && motionLevel() === "full" && !document.hidden;
  }

  /** Glides the cursor from `from`, where it was drawn, to its new cell, leaving a short trail. */
  glideCursor(from, previous, cursor) {
    this.glideAnimation?.cancel();
    this.glideAnimation = null;
    const to = this.cursorElement.getBoundingClientRect();
    const dx = from.left - to.left;
    const dy = from.top - to.top;
    if (Math.abs(dx) < 0.5 && Math.abs(dy) < 0.5) return;
    const animation = play(
      this.cursorElement,
      { full: [{ translate: `${dx}px ${dy}px` }, { translate: "0px 0px" }] },
      { duration: MOTION.GLIDE_MS, easing: MOTION.EASE_OUT },
    );
    if (!animation) return;
    this.glideAnimation = animation;
    whenFinished(animation, () => {
      if (this.glideAnimation === animation) this.glideAnimation = null;
    });
    const trail = glide(previous, cursor)?.trail;
    if (trail) this.leaveTrail(trail);
  }

  /** A bar over the cells the cursor crossed, shrinking towards where it landed. */
  leaveTrail({ row, col, cols, toRight }) {
    const trail = document.createElement("div");
    trail.className = "cursor-trail";
    trail.style.left = `calc(${col} * var(--cell-w))`;
    trail.style.top = `calc(${row} * var(--cell-h))`;
    trail.style.width = `calc(${cols} * var(--cell-w))`;
    trail.style.transformOrigin = toRight ? "right center" : "left center";
    this.grid.insertBefore(trail, this.cursorElement);
    const animation = play(
      trail,
      { full: [{ opacity: 0.35, transform: "scaleX(1)" }, { opacity: 0, transform: "scaleX(0)" }] },
      { duration: MOTION.TRAIL_MS, easing: MOTION.EASE_OUT, fill: "forwards" },
    );
    if (animation) animation.finished.finally(() => trail.remove()).catch(() => {});
    else trail.remove();
  }

  cellAt(row, col) {
    const layout = this.lineLayout;
    const line = layout ? row - layout.row : -1;
    if (line >= 0 && line < layout.height && (line > 0 || col >= layout.col)) {
      return cellIn(layout.rows[line] ?? [], col);
    }
    return cellIn(this.rowRuns[row] ?? [], col);
  }

  /** Says the shell is still starting (SPL-03). Styles keep it out of sight for quick starts. */
  showStarting() {
    if (this.starting) return;
    this.starting = document.createElement("div");
    this.starting.className = "starting";
    this.starting.setAttribute("role", "status");
    this.starting.textContent = "Starting shell…";
    this.element.append(this.starting);
  }

  hideStarting() {
    this.starting?.remove();
    this.starting = null;
  }

  /** The last `count` non-blank lines on screen. */
  lastLines(count) {
    return this.rowRuns
      .map(rowText)
      .filter((line) => line.trim())
      .slice(-count);
  }

  /**
   * Replaces the terminal with an error view that gives the reason and offers `actions`
   * (SPL-09). Its first action is the default.
   *
   * @param {{reason: string, detail?: string, actions: {label: string, run: () => void}[]}} failure
   */
  showFailure({ title: heading = "The shell didn’t start", reason, detail = "", actions }) {
    this.hideStarting();
    this.clearFailure();
    const failure = document.createElement("div");
    failure.className = "failure";
    failure.setAttribute("role", "alert");
    const title = document.createElement("strong");
    title.textContent = heading;
    const message = document.createElement("span");
    message.textContent = reason;
    failure.append(title, message);
    if (detail) {
      const output = document.createElement("pre");
      output.className = "failure-detail";
      output.textContent = detail;
      failure.append(output);
    }
    const buttons = document.createElement("div");
    buttons.className = "dialog-actions";
    actions.forEach(({ label, run }, index) => {
      const button = document.createElement("button");
      button.type = "button";
      button.textContent = label;
      if (index > 0) button.className = "secondary";
      button.addEventListener("click", run);
      buttons.append(button);
    });
    failure.append(buttons);
    // Tab and ⇧Tab go round its buttons (USA-01), whether or not macOS's Keyboard navigation
    // lets Tab reach buttons: the terminal behind it takes no keys.
    failure.addEventListener("keydown", (event) => {
      if (event.key !== "Tab" || event.metaKey || event.ctrlKey || event.altKey) return;
      const all = [...buttons.querySelectorAll("button")];
      const next = nextFocus(all.indexOf(document.activeElement), all.length, event.shiftKey);
      if (next === null) return;
      event.preventDefault();
      all[next].focus();
    });
    this.grid.hidden = true;
    this.element.append(failure);
    this.failure = failure;
  }

  /** Gives the keyboard to the error view's default action, if it shows. */
  focusFailure() {
    const button = this.failure?.querySelector("button");
    button?.focus();
    return Boolean(button);
  }

  /** Removes the error view and the failed shell's screen, for a new start. */
  clearFailure() {
    if (!this.failure) return;
    this.failure.remove();
    this.failure = null;
    // A session that failed after its shell exited leaves that said, too.
    this.element.querySelector(".exit-banner")?.remove();
    this.setRowCount(0);
    this.commandLine = null;
    this.frameCursor = null;
    this.drawCommandLine();
    this.placeCursor(null);
    for (const kind of Object.keys(this.layers)) this.setLayer(kind, null);
    this.mode = 0;
    this.offset = 0;
    this.newOutput = false;
    this.grid.hidden = false;
  }

  /** Keeps the last screen and says that the shell has exited (TERM-14). */
  showExit(message) {
    const banner = document.createElement("div");
    banner.className = "exit-banner";
    banner.setAttribute("role", "status");
    banner.textContent = message;
    this.element.append(banner);
    this.cursorElement.hidden = true;
  }
}

/** The character in cell `col` of a row drawn as `runs`. */
function cellIn(runs, col) {
  for (const run of runs) {
    const [start, text, , , flags] = run;
    const cells = runCells(run);
    if (col < start || col >= start + cells) continue;
    if (flags & FLAG.WIDE) return { text, wide: true };
    return { text: cells === 1 ? text : text[col - start], wide: false };
  }
  return { text: " ", wide: false };
}

/** The first cell from `from` on that shows anything, text or a background, or Infinity. */
export function firstContent(runs, from) {
  for (const run of runs ?? []) {
    const [start, text, , bg, flags] = run;
    const cells = runCells(run);
    if (start + cells <= from) continue;
    if (bg !== BG) return Math.max(start, from);
    if (cells === text.length && !(flags & FLAG.WIDE)) {
      for (let i = Math.max(0, from - start); i < text.length; i++) if (text[i] !== " ") return start + i;
    } else if (text.trim()) {
      return Math.max(start, from);
    }
  }
  return Infinity;
}

/** A row for the line just beyond an edge of the view. */
function edgeRow(row) {
  const element = document.createElement("div");
  element.className = "row edge";
  element.setAttribute("aria-hidden", "true");
  element.style.setProperty("--row", String(row));
  return element;
}

/** The cell size to draw with before the view has measured one. */
const DEFAULT_CELL = { width: 8, height: 16 };

/**
 * The elements that draw one run, each placed on its cell: the font's text, and the characters
 * Twominal draws itself as SVG (FNT-10). Each run is drawn on its own, so a ligature can form
 * only between identically styled characters (FNT-07).
 *
 * @param {[number, string, number, number, number, number]} run
 * @param {{width: number, height: number}} cell
 * @returns {HTMLElement[]}
 */
export function drawRun(run, cell) {
  const [, , fg, bg, flags, underlineColor] = run;
  const pieces = runPieces(run);
  return pieces.map(([col, text, glyph]) => {
    const span = document.createElement("span");
    span.style.left = `calc(${col} * var(--cell-w))`;
    const cells = pieces.length === 1 ? runCells(run) : text.length;
    if (glyph) {
      span.className = "glyph";
      span.style.width = `calc(${cells} * var(--cell-w))`;
      span.append(glyphSvg(text, cell));
    } else {
      span.textContent = text;
    }

    const [fore, back] = flags & FLAG.INVERSE ? [bg, fg] : [fg, bg];
    if (fore !== FG) span.style.color = cssColor(fore);
    if (back !== BG) {
      span.style.backgroundColor = cssColor(back);
      span.style.width = `calc(${cells} * var(--cell-w))`;
    }
    if (flags & FLAG.HIDDEN) span.style.color = "transparent";

    if (flags & FLAG.BOLD) span.classList.add("b");
    if (flags & FLAG.ITALIC) span.classList.add("i");
    if (flags & FLAG.DIM) span.classList.add("d");
    if (flags & FLAG.WIDE) span.classList.add("wide");
    if (flags & FLAG.SUGGESTION) span.classList.add("suggestion");
    if (flags & FLAG.INVISIBLE) {
      span.classList.add("invisible-char");
      span.style.width = `calc(${cells} * var(--cell-w))`;
    }

    const lines = [];
    if (flags & ANY_UNDERLINE) lines.push("underline");
    if (flags & FLAG.STRIKEOUT) lines.push("line-through");
    if (lines.length) {
      span.style.textDecorationLine = lines.join(" ");
      if (flags & FLAG.DOUBLE_UNDERLINE) span.style.textDecorationStyle = "double";
      else if (flags & FLAG.CURLY_UNDERLINE) span.style.textDecorationStyle = "wavy";
      else if (flags & FLAG.DOTTED_UNDERLINE) span.style.textDecorationStyle = "dotted";
      else if (flags & FLAG.DASHED_UNDERLINE) span.style.textDecorationStyle = "dashed";
      if (underlineColor !== FG) span.style.textDecorationColor = cssColor(underlineColor);
    }
    return span;
  });
}

/** An SVG that draws `text`, characters Twominal draws itself, in the current text colour. */
function glyphSvg(text, cell) {
  const svg = document.createElementNS(SVG, "svg");
  svg.setAttribute("viewBox", `0 0 ${text.length * cell.width} ${cell.height}`);
  svg.setAttribute("preserveAspectRatio", "none");
  svg.setAttribute("aria-hidden", "true");
  for (const { d, opacity, stroke } of glyphPaths(text, cell)) {
    const path = document.createElementNS(SVG, "path");
    path.setAttribute("d", d);
    if (stroke) {
      path.setAttribute("fill", "none");
      path.setAttribute("stroke", "currentColor");
      path.setAttribute("stroke-width", String(stroke));
    } else {
      path.setAttribute("fill", "currentColor");
      if (opacity) path.setAttribute("fill-opacity", String(opacity));
    }
    svg.append(path);
  }
  return svg;
}

/** Puts one cell's character in `element`, drawing it if Twominal draws it itself. */
function fillCell(element, text, cell) {
  if (isGlyph(text)) element.replaceChildren(glyphSvg(text, cell));
  else element.textContent = text;
}
