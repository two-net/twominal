// Smooth scrolling (ANI-01): the view follows the trackpad pixel by pixel.
//
// The session scrolls by whole lines. The fraction of a line in between is drawn by moving the
// view, using the line just above or below it that every frame carries. A whole line is handed to
// the session as soon as it is scrolled, but the view keeps it on screen as an offset until the
// frame that shows the scroll arrives; frames name the last scroll they show. So the content
// never jumps, however late that frame is. Offsets are in lines; positive is up, into history,
// which moves the content down.

const SEQ_LIMIT = 2 ** 32;

/**
 * @typedef {{ canUp: boolean, canDown: boolean }} Edges Whether there is a line above the view
 *   (history left) and below it (scrolled back), from the latest frame.
 */

export class ScrollTracker {
  constructor() {
    this.nextSeq = 1;
    this.reset();
  }

  /** Forgets the scroll in progress, e.g. when typing returns the view to the bottom. */
  reset() {
    /** The fraction of a line scrolled but not yet handed to the session. */
    this.remainder = 0;
    /** @type {{seq: number, lines: number}[]} Scrolls handed over but not yet shown. */
    this.inflight = [];
  }

  /** Whether the view is anywhere but on a whole line the session knows about. */
  get active() {
    return this.remainder !== 0 || this.inflight.length > 0;
  }

  /**
   * Adds a scroll of `lines`. Returns the whole lines to hand to the session now, with the
   * number its frames will echo, or null.
   *
   * @returns {{lines: number, seq: number} | null}
   */
  wheel(lines) {
    this.remainder += lines;
    const whole = Math.trunc(this.remainder);
    if (whole === 0) return null;
    this.remainder -= whole;
    return this.send(whole);
  }

  /** @returns {{lines: number, seq: number}} */
  send(lines) {
    const seq = this.nextSeq;
    this.nextSeq = (this.nextSeq % (SEQ_LIMIT - 1)) + 1;
    this.inflight.push({ seq, lines });
    return { lines, seq };
  }

  /** A frame shows every scroll up to number `seq`. */
  ack(seq) {
    if (this.inflight.length === 0) return;
    // Numbers wrap after 2³² scrolls: the newest request is the one sent last.
    const index = this.inflight.findIndex((request) => request.seq === seq);
    if (index >= 0) this.inflight.splice(0, index + 1);
  }

  /** Lines handed over and not yet shown. */
  pending() {
    return this.inflight.reduce((sum, request) => sum + request.lines, 0);
  }

  /**
   * How far to move the view from where its frame draws it, in lines, at most one line either
   * way: the frame carries one line beyond each edge. Scrolling stops at the top of history and
   * at the bottom, where there is no line to show.
   *
   * @param {Edges} edges
   */
  offset({ canUp, canDown }) {
    const total = this.remainder + this.pending();
    if ((total > 0 && !canUp) || (total < 0 && !canDown)) {
      if (Math.sign(this.remainder) === Math.sign(total)) this.remainder = 0;
      return 0;
    }
    return Math.max(-1, Math.min(1, total));
  }

  /**
   * Where a scroll that has ended comes to rest: the nearest whole line, which becomes the
   * remainder so the view eases there. Returns that offset, -1, 0 or 1.
   *
   * @param {Edges} edges
   */
  settle({ canUp, canDown }) {
    let target = Math.sign(this.remainder) * Math.round(Math.abs(this.remainder));
    if ((target > 0 && !canUp) || (target < 0 && !canDown)) target = 0;
    this.remainder = target;
    return target;
  }

  /** Hands the line the view came to rest on to the session, once it has eased there. */
  land() {
    if (this.remainder === 0) return null;
    const lines = this.remainder;
    this.remainder = 0;
    return this.send(lines);
  }

  /** Picks up from where the view is drawn now, `lines` from its frame, e.g. mid-settle. */
  resumeFrom(lines) {
    this.remainder = lines - this.pending();
  }
}
