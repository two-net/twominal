import assert from "node:assert/strict";
import { test } from "node:test";

import { ScrollTracker } from "../../src/js/scroll.js";

const BOTH = { canUp: true, canDown: true };

test("part of a line moves the view without asking the session", () => {
  const scroll = new ScrollTracker();
  assert.equal(scroll.wheel(0.4), null);
  assert.equal(scroll.wheel(0.3), null);
  assert.ok(Math.abs(scroll.offset(BOTH) - 0.7) < 1e-9);
  assert.equal(scroll.active, true);
});

test("whole lines go to the session, numbered in order", () => {
  const scroll = new ScrollTracker();
  assert.deepEqual(scroll.wheel(1.25), { lines: 1, seq: 1 });
  assert.deepEqual(scroll.wheel(-2.5), { lines: -2, seq: 2 }, "-2.25: two lines down, a quarter left");
  assert.equal(scroll.pending(), -1);
  assert.ok(Math.abs(scroll.remainder + 0.25) < 1e-9);
});

test("the view holds still while a line is on its way, and when it arrives", () => {
  const scroll = new ScrollTracker();
  scroll.wheel(0.9);
  const request = scroll.wheel(0.2);
  assert.equal(request.lines, 1);
  // Handed over but not yet shown: the view keeps drawing it.
  assert.ok(Math.abs(scroll.offset(BOTH) - 1) < 1e-9, "clamped to the one line beyond the edge");
  // The frame that shows it moves the content a line, and the offset drops by as much.
  scroll.ack(request.seq);
  assert.ok(Math.abs(scroll.offset(BOTH) - 0.1) < 1e-9);
});

test("a frame shows every scroll up to the number it names", () => {
  const scroll = new ScrollTracker();
  const first = scroll.wheel(1);
  const second = scroll.wheel(1);
  scroll.wheel(1);
  scroll.ack(0);
  assert.equal(scroll.pending(), 3, "an older frame changes nothing");
  scroll.ack(second.seq);
  assert.equal(scroll.pending(), 1);
  scroll.ack(first.seq);
  assert.equal(scroll.pending(), 1, "numbers already shown are gone");
});

test("scrolling stops at the top of history and at the bottom", () => {
  const scroll = new ScrollTracker();
  scroll.wheel(0.6);
  assert.equal(scroll.offset({ canUp: false, canDown: true }), 0);
  assert.equal(scroll.remainder, 0, "no scroll stored up past the top");

  scroll.wheel(-0.6);
  assert.equal(scroll.offset({ canUp: true, canDown: false }), 0);
  assert.equal(scroll.remainder, 0, "nor past the bottom");

  scroll.wheel(-0.4);
  assert.ok(Math.abs(scroll.offset({ canUp: false, canDown: true }) + 0.4) < 1e-9, "the other way still moves");
});

test("a scroll comes to rest on the nearest whole line", () => {
  const scroll = new ScrollTracker();
  scroll.wheel(0.3);
  assert.equal(scroll.settle(BOTH), 0);
  assert.equal(scroll.land(), null);

  scroll.wheel(0.6);
  assert.equal(scroll.settle(BOTH), 1);
  assert.equal(scroll.offset(BOTH), 1, "eases to a whole line first");
  const request = scroll.land();
  assert.equal(request.lines, 1);
  assert.equal(scroll.offset(BOTH), 1, "and stays there until the session shows it");
  scroll.ack(request.seq);
  assert.equal(scroll.offset(BOTH), 0);
  assert.equal(scroll.active, false);

  scroll.wheel(-0.7);
  assert.equal(scroll.settle(BOTH), -1);
  scroll.reset();
  scroll.wheel(-0.7);
  assert.equal(scroll.settle({ canUp: true, canDown: false }), 0, "never past the bottom");
});

test("a new scroll picks up from where the view is drawn", () => {
  const scroll = new ScrollTracker();
  scroll.wheel(1.5);
  scroll.resumeFrom(0.8);
  assert.ok(Math.abs(scroll.offset(BOTH) - 0.8) < 1e-9);
});

test("reset forgets everything", () => {
  const scroll = new ScrollTracker();
  scroll.wheel(2.5);
  scroll.reset();
  assert.equal(scroll.active, false);
  assert.equal(scroll.offset(BOTH), 0);
  assert.equal(scroll.wheel(1).seq, 2, "numbers keep counting");
});
