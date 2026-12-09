import { test } from "node:test";
import assert from "node:assert/strict";

import { createRecorder, perf } from "../../src/js/perf.js";

/** A recorder on a fake clock: `frame(time)` draws a frame then, `flush()` sends what it has. */
function fake({ animating = () => false } = {}) {
  let now = 0;
  let callbacks = [];
  const sent = [];
  const timers = [];
  const recorder = createRecorder({
    send: (entries) => sent.push(...entries),
    now: () => now,
    timeOrigin: 1_000_000,
    raf: (callback) => callbacks.push(callback),
    every: (callback, ms) => timers.push({ callback, ms }),
    animating,
  });
  return {
    recorder,
    sent,
    timers,
    at(time) {
      now = time;
    },
    frame(time) {
      now = time;
      const due = callbacks;
      callbacks = [];
      for (const callback of due) callback(time);
    },
    flush() {
      recorder.flush();
      return sent.splice(0);
    },
  };
}

const key = (key, timeStamp, extra = {}) => ({ key, timeStamp, metaKey: false, ctrlKey: false, ...extra });
const latencies = (entries, name) => entries.find((entry) => entry.kind === "latency" && entry.name === name)?.ms;

test("it is off until started", () => {
  assert.equal(perf.since(), null);
  perf.keyDown(key("a", 1), "program");
  perf.drawn();
  perf.flush();
});

test("a key is timed to the frame that shows it, apart by where it went", () => {
  const page = fake();
  page.at(105);
  page.recorder.keyDown(key("a", 100), "commandLine");
  page.recorder.drawn();
  page.frame(112);
  page.at(205);
  page.recorder.keyDown(key("b", 200), "program");
  page.frame(208);
  // The program's echo comes in a later frame.
  page.recorder.drawn();
  page.frame(225);
  const entries = page.flush();
  assert.deepEqual(latencies(entries, "key:commandLine"), [12]);
  assert.deepEqual(latencies(entries, "key:program"), [25]);
});

test("keys that type nothing are not timed, nor those drawn too late to be theirs", () => {
  const page = fake();
  page.at(10);
  page.recorder.keyDown(key("Shift", 5), "program");
  page.recorder.keyDown(key("c", 5, { metaKey: true }), "program");
  page.recorder.keyDown(key("x", 5), "program");
  page.at(3000);
  page.recorder.drawn();
  page.frame(3010);
  assert.equal(latencies(page.flush(), "key:program"), undefined);
});

test("an answer is timed from the key that asked for it", () => {
  const page = fake();
  page.at(50);
  page.recorder.keyDown(key("g", 50), "commandLine");
  const since = page.recorder.since();
  page.recorder.drawn();
  page.frame(55);
  page.recorder.replied("highlight", since);
  page.recorder.replied("suggestion", null);
  page.frame(64);
  const entries = page.flush();
  assert.deepEqual(latencies(entries, "highlight"), [14]);
  assert.equal(latencies(entries, "suggestion"), undefined);
});

test("while scrolling, late frames are counted against the usual frame time", () => {
  const page = fake();
  page.at(0);
  page.recorder.busy("scroll");
  // 60 Hz with one frame missed, then quiet.
  for (const time of [0, 16, 32, 48, 80, 96, 112]) page.frame(time);
  page.frame(700);
  page.frame(716);
  const frames = page.flush().filter((entry) => entry.kind === "frames");
  assert.equal(frames.length, 1);
  assert.equal(frames[0].reason, "scroll");
  assert.equal(frames[0].frames, 6);
  assert.equal(frames[0].dropped, 1);
  assert.equal(frames[0].periodMs, 16);
  assert.equal(frames[0].maxGapMs, 32);
});

test("frames from sessions while hidden are counted", () => {
  const page = fake();
  page.recorder.frame(false);
  page.recorder.frame(true);
  page.recorder.frame(true);
  const counted = page.flush().find((entry) => entry.kind === "page-frames");
  assert.deepEqual({ ...counted }, { kind: "page-frames", received: 3, hidden: 2 });
});

test("marks say when, counted from the Unix epoch", () => {
  const page = fake();
  page.at(42);
  page.recorder.mark("ready", undefined, { tab: 1 });
  page.recorder.mark("first-frame", 7);
  const marks = page.flush().filter((entry) => entry.kind === "mark");
  assert.deepEqual(marks, [
    { kind: "mark", name: "ready", at: 1_000_042, tab: 1 },
    { kind: "mark", name: "first-frame", at: 1_000_007 },
  ]);
});

test("it writes out every two seconds and looks for animations in between", () => {
  let animating = false;
  const page = fake({ animating: () => animating });
  assert.deepEqual(
    page.timers.map((timer) => timer.ms),
    [2000, 250],
  );
  animating = true;
  page.at(0);
  page.timers[1].callback();
  for (let time = 0; time <= 160; time += 16) page.frame(time);
  animating = false;
  page.frame(800);
  const frames = page.sent.length ? page.sent : page.flush();
  assert.equal(frames.find((entry) => entry.kind === "frames")?.reason, "animation");
});
