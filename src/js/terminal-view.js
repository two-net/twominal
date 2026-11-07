// Terminal view: draws one session's frames. Frames are plain data from the Terminal Core and
// are only ever written with textContent and CSSOM, never parsed as HTML.

import { FADE_IN, MOTION, motionLevel, play, whenFinished } from "./motion.js";

const FG = -1;
const BG = -2;
const RGB = 0x1000000;

const FLAG = {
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
};
const ANY_UNDERLINE =
  FLAG.UNDERLINE | FLAG.DOUBLE_UNDERLINE | FLAG.CURLY_UNDERLINE | FLAG.DOTTED_UNDERLINE | FLAG.DASHED_UNDERLINE;

export const MODE = {
  APP_CURSOR: 1,
  BRACKETED_PASTE: 1 << 1,
  ALT_SCREEN: 1 << 2,
  SHOW_CURSOR: 1 << 3,
  APP_KEYPAD: 1 << 4,
  FOCUS_IN_OUT: 1 << 5,
};

const CURSOR_SHAPES = ["block", "underline", "beam", "hollow"];

/** Font sizes the terminal may zoom to, in points (USA-06). */
export const FONT_SIZE = { MIN: 8, MAX: 72, DEFAULT: 13 };

/** The font size after a zoom action (TERM-15): one point bigger or smaller, or the default. */
export function zoomedFontSize(size, action) {
  if (action === "zoom-reset") return FONT_SIZE.DEFAULT;
  const step = action === "zoom-in" ? 1 : action === "zoom-out" ? -1 : 0;
  return Math.max(FONT_SIZE.MIN, Math.min(FONT_SIZE.MAX, size + step));
}

/** CSS for a colour from a frame: theme variables for defaults and the 16 colours, else RGB. */
export function cssColor(color) {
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

// Characters the Terminal Core may put several of in one run, one cell each. Anything else is a
// run of its own: one cell, or two when wide.
const PLAIN = /^[\x20-\x7e─-▟]*$/;

/** How many cells a run covers. */
export function runCells([, text, , , flags]) {
  if (flags & FLAG.WIDE) return 2;
  return PLAIN.test(text) ? text.length : 1;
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
 * was ready.
 *
 * @param {{error: string} | {code: number|null}} cause
 */
export function failureReason(cause) {
  if ("error" in cause) return String(cause.error);
  if (cause.code === null || cause.code === undefined) return "The shell was terminated while starting.";
  if (cause.code === 0) return "The shell exited while starting.";
  return `The shell exited with status ${cause.code} while starting.`;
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

/** How many cells fit in `container`. */
export function fitGrid(container, cell) {
  const rect = container.getBoundingClientRect();
  return {
    cols: Math.max(1, Math.floor(rect.width / cell.width)),
    rows: Math.max(1, Math.floor(rect.height / cell.height)),
  };
}

export class TerminalView {
  /**
   * @param {HTMLElement} parent
   * @param {{ smoothCursor?: () => boolean }} options `smoothCursor`: whether the Smooth Cursor
   *   Motion setting is on (ANI-07).
   */
  constructor(parent, { smoothCursor = () => false } = {}) {
    this.smoothCursor = smoothCursor;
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
    this.grid.append(this.edges.above, this.edges.below, this.marks, this.cursorElement);
    this.element.append(this.grid);
    parent.append(this.element);

    this.rowElements = [];
    this.rowRuns = [];
    this.cols = 0;
    this.mode = 0;
    this.offset = 0;
    this.cursor = null;
    this.shift = 0;
    /** How far the view is drawn from its frame for smooth scrolling, in lines (positive: down). */
    this.pixelScroll = 0;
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

  /** The row the cursor is on, which stands in for the line being edited. */
  cursorRow() {
    return this.cursor ? this.cursor[0] : Math.max(0, this.rowElements.length - 1);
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

  /** Eases the view to its pixel scroll while `on`, as a scroll comes to rest. */
  setSettling(on) {
    this.grid.classList.toggle("settling", on);
  }

  /** Where the view is drawn now, in lines from its frame, including an easing in progress. */
  drawnPixelScroll(cellHeight) {
    const translate = getComputedStyle(this.grid).translate;
    const y = Number.parseFloat(translate.split(" ")[1] ?? "0");
    return Number.isFinite(y) && cellHeight > 0 ? y / cellHeight : this.pixelScroll;
  }

  applyFrame(frame) {
    // A new size means the cursor jumps rather than glides.
    if (frame.cols !== this.cols || frame.rows !== this.rowElements.length) this.still = true;
    this.cols = frame.cols;
    this.setRowCount(frame.rows);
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
    this.edges.above.replaceChildren(...(frame.above ?? []).map(drawRun));
    this.edges.below.replaceChildren(...(frame.below ?? []).map(drawRun));
    this.canUp = Boolean(frame.above);
    this.canDown = Boolean(frame.below);
    this.mode = frame.mode;
    this.offset = frame.offset;
    this.newOutput = frame.newOutput;
    this.find = frame.find ?? null;
    this.placeCursor(frame.cursor);
    this.setLayer("selection", frame.selection ? [frame.selection] : null);
    this.setLayer("matches", frame.matches);
    this.setLayer("focused", frame.focused ? [frame.focused] : null);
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
    this.rowElements[row].replaceChildren(...(this.rowRuns[row] ?? []).map(drawRun));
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
    this.cursorChar.textContent = text;
    // A new shape scales into place by its transition; with reduced motion it fades in instead.
    // A hollow cursor, or any cursor in a window in the background, shows only its outline.
    if (previous && previous[2] !== shape && shape !== 3 && document.body.classList.contains("window-focused")) {
      play(this.cursorShape, { reduced: FADE_IN }, { duration: MOTION.MORPH_MS, easing: MOTION.EASE_OUT });
    }
    if (glideFrom) this.glideCursor(glideFrom, previous, cursor);
    // Programs may ask for a steady cursor (TERM-03).
    if (!blink) return;
    // Restart the blink whenever the cursor moves, so it is visible while typing.
    if (moved) void element.offsetWidth;
    element.classList.add("blink");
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
    for (const run of this.rowRuns[row] ?? []) {
      const [start, text, , , flags] = run;
      const cells = runCells(run);
      if (col < start || col >= start + cells) continue;
      if (flags & FLAG.WIDE) return { text, wide: true };
      return { text: cells === 1 ? text : text[col - start], wide: false };
    }
    return { text: " ", wide: false };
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
  showFailure({ reason, detail = "", actions }) {
    this.hideStarting();
    this.clearFailure();
    const failure = document.createElement("div");
    failure.className = "failure";
    failure.setAttribute("role", "alert");
    const title = document.createElement("strong");
    title.textContent = "The shell didn’t start";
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
    this.setRowCount(0);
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

/** A row for the line just beyond an edge of the view. */
function edgeRow(row) {
  const element = document.createElement("div");
  element.className = "row edge";
  element.setAttribute("aria-hidden", "true");
  element.style.setProperty("--row", String(row));
  return element;
}

function drawRun(run) {
  const [col, text, fg, bg, flags, underlineColor] = run;
  const span = document.createElement("span");
  span.textContent = text;
  span.style.left = `calc(${col} * var(--cell-w))`;

  const [fore, back] = flags & FLAG.INVERSE ? [bg, fg] : [fg, bg];
  if (fore !== FG) span.style.color = cssColor(fore);
  if (back !== BG) {
    span.style.backgroundColor = cssColor(back);
    span.style.width = `calc(${runCells(run)} * var(--cell-w))`;
  }
  if (flags & FLAG.HIDDEN) span.style.color = "transparent";

  if (flags & FLAG.BOLD) span.classList.add("b");
  if (flags & FLAG.ITALIC) span.classList.add("i");
  if (flags & FLAG.DIM) span.classList.add("d");
  if (flags & FLAG.WIDE) span.classList.add("wide");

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
}
