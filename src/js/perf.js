// Measures the performance targets (SRS §5.1) in the running app, for tests/perf/measure.mjs.
//
// Off unless the app was started with TWOMINAL_PERF naming a log file. Until `perf.start` turns
// it on, every call here returns at once. On, it measures what the page sees and sends it to the
// app every two seconds, which adds it to the log:
//
// - marks, such as the first frame and the prompt accepting input (PERF-01, PERF-02);
// - from a key press to the frame that shows it, at the command line or from the program
//   (PERF-03), and to the frame that shows an answer it asked for: its highlighting, a
//   suggestion, the completion menu, Find's results (PERF-03, PERF-04, PERF-09);
// - while scrolling, animating or taking output, how many frames came late and the longest gap
//   between frames, during which input waits (PERF-05, PERF-06);
// - frames that came while the window was hidden (PERF-08).

const FLUSH_MS = 2000;
/** A key not drawn by then drew nothing, such as a modifier or a shortcut. */
const KEY_EXPIRY_MS = 1000;
/** An answer later than this is for something else; it is not counted. */
const REPLY_EXPIRY_MS = 5000;
/** Frames are watched until this long after the last scroll, output or animation. */
const BUSY_MS = 500;
/** How often to look for animations that started meanwhile. */
const ANIMATION_CHECK_MS = 250;
/** What keeps frames watched, most telling first. */
const REASONS = ["scroll", "animation", "output"];

/**
 * A recorder, with what it needs from the page passed in, so tests can drive it.
 *
 * @param {{
 *   send: (entries: object[]) => void,
 *   now: () => number,
 *   timeOrigin: number,
 *   raf: (callback: (time: number) => void) => void,
 *   every: (callback: () => void, ms: number) => void,
 *   animating?: () => boolean,
 * }} env `now` and the times `raf` passes count from `timeOrigin`, in milliseconds.
 */
export function createRecorder(env) {
  const entries = [];
  /** Latencies in milliseconds, by name. */
  const samples = new Map();
  /** Keys pressed and not drawn yet: when, and where they went. */
  let keys = [];
  let lastKey = null;
  let drawScheduled = false;
  const frames = { received: 0, hidden: 0 };
  /** When each reason last kept frames watched. */
  const busyAt = new Map();
  let watching = null;

  const epoch = (time) => env.timeOrigin + time;
  const sample = (name, ms) => {
    if (!(ms >= 0)) return;
    if (!samples.has(name)) samples.set(name, []);
    samples.get(name).push(Math.round(ms * 100) / 100);
  };

  /** Calls `callback` with the time of the next frame drawn. */
  const nextFrame = (callback) => env.raf((time) => callback(time));

  function reason(now) {
    return REASONS.find((name) => now - (busyAt.get(name) ?? -Infinity) < BUSY_MS) ?? null;
  }

  function watchFrames() {
    if (watching) return;
    watching = { reason: null, last: null, gaps: [] };
    const step = (time) => {
      if (env.animating?.()) busyAt.set("animation", time);
      const now = reason(time);
      if (!now) {
        settle();
        watching = null;
        return;
      }
      if (watching.reason !== now) {
        settle();
        watching = { reason: now, last: null, gaps: [] };
      }
      if (watching.last !== null) watching.gaps.push(time - watching.last);
      watching.last = time;
      env.raf(step);
    };
    env.raf(step);
  }

  /** Records the frames watched for one reason: how many, how many came late, the longest gap. */
  function settle() {
    const { reason: why, gaps } = watching ?? {};
    if (!why || gaps.length < 2) return;
    const sorted = [...gaps].sort((a, b) => a - b);
    const period = sorted[Math.floor(sorted.length / 2)];
    let dropped = 0;
    for (const gap of gaps) dropped += Math.max(0, Math.round(gap / period) - 1);
    entries.push({
      kind: "frames",
      reason: why,
      frames: gaps.length,
      dropped,
      periodMs: Math.round(period * 100) / 100,
      maxGapMs: Math.round(sorted[sorted.length - 1] * 100) / 100,
      at: epoch(env.now()),
    });
  }

  function flush() {
    if (watching?.gaps.length >= 2) {
      // A long busy stretch is written out in parts.
      settle();
      watching.gaps = [];
    }
    for (const [name, ms] of samples) entries.push({ kind: "latency", name, ms });
    samples.clear();
    if (frames.received) {
      entries.push({ kind: "page-frames", received: frames.received, hidden: frames.hidden });
      frames.received = frames.hidden = 0;
    }
    if (entries.length) env.send(entries.splice(0));
  }

  env.every(flush, FLUSH_MS);
  if (env.animating) {
    env.every(() => {
      if (env.animating()) {
        busyAt.set("animation", env.now());
        watchFrames();
      }
    }, ANIMATION_CHECK_MS);
  }

  return {
    flush,

    /** Something happened at `at` (default now), such as the first frame. */
    mark(name, at = env.now(), detail = {}) {
      entries.push({ kind: "mark", name, at: epoch(at), ...detail });
    },

    /**
     * A key was pressed, going to `where`: "commandLine" or "program". Only keys that type or
     * erase are timed; others may draw nothing.
     */
    keyDown(event, where) {
      if (event.metaKey || event.ctrlKey || event.isComposing) return;
      if (event.key.length !== 1 && event.key !== "Backspace") return;
      const now = env.now();
      // Event times count from the time origin; one that doesn't is not trusted.
      const time = event.timeStamp > 0 && event.timeStamp <= now ? event.timeStamp : now;
      keys.push({ time, where });
      lastKey = time;
    },

    /** When the last timed key was pressed, for the answers it asks for. */
    since() {
      return lastKey;
    },

    /** The page drew what a key changed: its frame shows it. */
    drawn() {
      if (!keys.length || drawScheduled) return;
      drawScheduled = true;
      nextFrame((time) => {
        drawScheduled = false;
        for (const key of keys) {
          if (time - key.time <= KEY_EXPIRY_MS) sample(`key:${key.where}`, time - key.time);
        }
        keys = [];
      });
    },

    /** The page drew an answer named `name` to what was asked at `since`. */
    replied(name, since) {
      if (since === null || since === undefined) return;
      nextFrame((time) => {
        if (time - since <= REPLY_EXPIRY_MS) sample(name, time - since);
      });
    },

    /** A frame came from a session. */
    frame(hidden) {
      frames.received++;
      if (hidden) frames.hidden++;
      else this.busy("output");
    },

    /** Frames are worth watching for a while: the user scrolls, or output streams. */
    busy(why) {
      busyAt.set(why, env.now());
      watchFrames();
    },
  };
}

/** Does nothing until `start`. */
const off = {
  flush() {},
  mark() {},
  keyDown() {},
  since() {
    return null;
  },
  drawn() {},
  replied() {},
  frame() {},
  busy() {},
};

/** The page's recorder: on only when the app records measurements. */
export const perf = { ...off };

/**
 * Turns the recorder on, sending what it measures with `send`. Records the first frame the page
 * drew, which the app's init script noted before any of the page's scripts ran.
 */
export function startRecording(send) {
  const recorder = createRecorder({
    send,
    now: () => performance.now(),
    timeOrigin: performance.timeOrigin,
    raf: (callback) => requestAnimationFrame(callback),
    every: (callback, ms) => setInterval(callback, ms),
    animating: () =>
      document
        .getAnimations()
        .some((animation) => animation.playState === "running" && animation.effect?.getTiming?.().iterations !== Infinity),
  });
  Object.assign(perf, recorder);
  recorder.mark("navigation", 0);
  // The init script's frame may still be to come.
  const firstFrame = () => {
    const time = globalThis.__twominalFirstFrame;
    if (typeof time === "number") recorder.mark("first-frame", time);
    else requestAnimationFrame(firstFrame);
  };
  firstFrame();
  addEventListener("pagehide", () => recorder.flush());
}
