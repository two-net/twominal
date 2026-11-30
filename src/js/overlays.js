// Overlay placement (UI-04): overlays never hide the line being edited, which is the smart
// command line's rows while it shows (§4.6), else the cursor's row.

import { FADE_IN, FADE_OUT, MOTION, play, whenFinished } from "./motion.js";

/** Overlays drop in and lift out; with reduced motion they only fade (ANI-01, ANI-05). */
const OVERLAY_IN = {
  full: [
    { opacity: 0, transform: "translateY(-4px)" },
    { opacity: 1, transform: "none" },
  ],
  reduced: FADE_IN,
};
const OVERLAY_OUT = {
  full: [
    { opacity: 1, transform: "none" },
    { opacity: 0, transform: "translateY(-4px)" },
  ],
  reduced: FADE_OUT,
};

/**
 * Places an overlay `height` rows tall on a view `rows` rows tall, around the line being edited,
 * which takes rows `editTop` to `editBottom`. The line may run on below the view, when a long
 * command wraps; the content then moves up so its last row is in sight.
 *
 * - `below`: just under the edit rows. When there is not enough room, `shift` says how many rows
 *   to move the content up; `top` is then relative to the shifted view.
 * - `top` / `bottom`: a bar at that edge, moved to the other edge if it would cover the edit rows.
 * - `corner`: a one-row badge at the bottom right, or the top right when the edit rows reach the
 *   last row.
 *
 * Returns `{ top, height, shift, edge }`, or `{ hidden: true }` when the view is too small.
 */
export function placeOverlay({ rows, editTop, editBottom = editTop, height, anchor }) {
  if (rows < 2) return { hidden: true };
  const fit = clamp(height, 1, rows - 1);
  // Bring the last edit row into the view, then work with the rows as shown.
  const overflow = editOverflow(rows, editBottom);
  const bottom = clamp(editBottom - overflow, 0, rows - 1);
  const top = clamp(editTop - overflow, 0, bottom);

  switch (anchor) {
    case "below": {
      const room = rows - 1 - bottom;
      const shift = overflow + Math.max(0, fit - room);
      return { top: editBottom - shift + 1, height: fit, shift, edge: "below" };
    }
    case "top":
    case "bottom": {
      const atTop = { top: 0, height: fit, shift: overflow, edge: "top" };
      const atBottom = { top: rows - fit, height: fit, shift: overflow, edge: "bottom" };
      const [first, second] = anchor === "top" ? [atTop, atBottom] : [atBottom, atTop];
      const clear = (placement) => !coversAny(placement, top, bottom);
      if (clear(first)) return first;
      if (clear(second)) return second;
      return placeOverlay({ rows, editTop, editBottom, height: fit, anchor: "below" });
    }
    default: {
      const badge = bottom === rows - 1 ? 0 : rows - 1;
      return { top: badge, height: 1, shift: overflow, edge: badge === 0 ? "top" : "bottom" };
    }
  }
}

/** How many rows the content moves up so edit row `editBottom` shows on a view `rows` rows tall. */
export function editOverflow(rows, editBottom) {
  return Math.max(0, editBottom - (rows - 1));
}

/** Whether a placement covers any row from `top` to `bottom`. */
function coversAny(placement, top, bottom) {
  return placement.top <= bottom && placement.top + placement.height > top;
}

/** Whether a placement covers `row`. */
export function covers(placement, row) {
  return !placement.hidden && row >= placement.top && row < placement.top + placement.height;
}

function clamp(value, min, max) {
  return Math.max(min, Math.min(max, value));
}

/**
 * Mounts overlays over the terminal and keeps them placed as the cursor moves. Each one, such as
 * the find bar, the indicators, the completion menu and history search, animates as it opens
 * and closes. Shifting is presentation only: the terminal view is moved, never the grid itself.
 */
export class OverlayHost {
  /**
   * @param {HTMLElement} layer
   * @param {{ metrics: () => {rows: number, editTop: number, editBottom: number}, setShift: (rows: number) => void }} view
   */
  constructor(layer, view) {
    this.layer = layer;
    this.view = view;
    this.overlays = new Map();
    /** Elements of closed overlays, fading out, and how. */
    this.leaving = new Map();
  }

  /**
   * Shows `element` as overlay `id`. `height` is in rows. Showing the overlay that is already
   * there only places it again; one still closing comes straight back.
   */
  show(id, element, { anchor, height = 1 }) {
    const current = this.overlays.get(id);
    if (current && current.element !== element) this.hide(id);
    const opening = current?.element !== element;
    this.stopLeaving(element);
    this.overlays.set(id, { element, anchor, height });
    if (opening) this.layer.append(element);
    this.layout();
    if (opening) play(element, OVERLAY_IN, { duration: MOTION.ENTER_MS, easing: MOTION.EASE_OUT });
  }

  /** Closes overlay `id` at once; its element fades out after, taking no more input. */
  hide(id) {
    const overlay = this.overlays.get(id);
    if (!overlay) return;
    this.overlays.delete(id);
    this.layout();
    this.leave(overlay.element);
  }

  leave(element) {
    const fade = play(element, OVERLAY_OUT, { duration: MOTION.LEAVE_MS, easing: MOTION.EASE_IN, fill: "forwards" });
    if (!fade) {
      element.remove();
      return;
    }
    element.classList.add("leaving");
    this.leaving.set(element, fade);
    whenFinished(fade, () => {
      if (this.leaving.get(element) !== fade) return;
      this.leaving.delete(element);
      element.classList.remove("leaving");
      element.remove();
      // Its end state holds it invisible; drop it, since the same element may open again.
      fade.cancel();
    });
  }

  /** Cuts short `element` fading out, as it opens again (ANI-04). */
  stopLeaving(element) {
    const fade = this.leaving.get(element);
    if (!fade) return;
    this.leaving.delete(element);
    fade.cancel();
    element.classList.remove("leaving");
  }

  has(id) {
    return this.overlays.has(id);
  }

  layout() {
    const { rows, editTop, editBottom } = this.view.metrics();
    const placements = [...this.overlays.values()].map((overlay) => [
      overlay,
      placeOverlay({ rows, editTop, editBottom, height: overlay.height, anchor: overlay.anchor }),
    ]);
    // A long command shows whole even with no overlay open.
    const shift = Math.max(
      rows > 1 ? editOverflow(rows, editBottom) : 0,
      ...placements.map(([, placement]) => placement.shift ?? 0),
    );
    for (const [overlay, placement] of placements) {
      overlay.element.hidden = Boolean(placement.hidden);
      if (placement.hidden) continue;
      // Every `below` overlay shares the largest shift, so place it from that.
      const top = placement.edge === "below" ? editBottom - shift + 1 : placement.top;
      overlay.element.style.top = `calc(${top} * var(--cell-h))`;
      overlay.element.dataset.edge = placement.edge;
    }
    this.view.setShift(shift);
  }
}
