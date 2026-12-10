import assert from "node:assert/strict";
import { mock, test } from "node:test";

import { MOTION } from "../../src/js/motion.js";
import { SPLASH, Splash, splashKey } from "../../src/js/splash.js";

/** An animation of the splash's entrance, which plays until `end` is called. */
function playing(iterations = 1) {
  let end;
  const finished = new Promise((resolve) => (end = resolve));
  return { effect: { getTiming: () => ({ iterations }) }, finished, end };
}

/** A splash layer with `animations` playing in it. */
function layer(animations = []) {
  return {
    style: {},
    removed: false,
    remove() {
      this.removed = true;
    },
    getAnimations: () => animations,
  };
}

/**
 * Runs `body` with a document at motion level `motion`, its timeline at `time` ms, and timers
 * that move only as the test says.
 */
async function withPage(motion, time, body) {
  globalThis.document = { documentElement: { dataset: { motion, splash: "" } }, hidden: false, timeline: { currentTime: time } };
  mock.timers.enable({ apis: ["setTimeout"] });
  try {
    await body();
  } finally {
    mock.timers.reset();
    delete globalThis.document;
  }
}

const settled = () => new Promise((resolve) => setImmediate(resolve));

test("the splash stays for its entrance, then until the shell is ready, but never past 2 s", async () => {
  await withPage("full", 100, async () => {
    // A quick shell waits for the entrance.
    const logo = playing();
    const blink = playing(Infinity);
    const quick = layer([logo, blink]);
    const splash = new Splash(quick);
    splash.ready();
    await settled();
    assert.equal(splash.isOpen, true, "the entrance is still playing");
    logo.end();
    await settled();
    assert.equal(splash.isOpen, false, "closed once it has played; the cursor's blink isn't waited for");
    assert.equal(quick.removed, true);
    assert.equal("splash" in globalThis.document.documentElement.dataset, false);
  });
  await withPage("full", 100, async () => {
    // A slower shell is waited for, after the entrance.
    const splash = new Splash(layer([]));
    await settled();
    assert.equal(splash.isOpen, true);
    splash.ready();
    await settled();
    assert.equal(splash.isOpen, false);
  });
  await withPage("full", 300, async () => {
    // A shell still starting gets the window, which says so, 2 s after the page started.
    const splash = new Splash(layer([playing()]));
    mock.timers.tick(SPLASH.MAX_MS - 300 - 1);
    assert.equal(splash.isOpen, true);
    mock.timers.tick(1);
    assert.equal(splash.isOpen, false);
    await splash.closed;
  });
  await withPage("full", 100, async () => {
    // The same if the entrance never ends, as when the window can't be seen.
    const splash = new Splash(layer([playing()]));
    splash.ready();
    mock.timers.tick(SPLASH.MAX_MS);
    assert.equal(splash.isOpen, false);
  });
});

test("with reduced motion or animations off the splash goes as soon as the shell is ready", async () => {
  for (const motion of ["reduced", "off"]) {
    await withPage(motion, 100, async () => {
      const splash = new Splash(layer([playing()]));
      await settled();
      assert.equal(splash.isOpen, true, motion);
      splash.ready();
      await settled();
      assert.equal(splash.isOpen, false, `${motion}: its fade isn't waited for`);
    });
  }
});

test("the splash's timings stay within the SRS limits", () => {
  const { LOGO_MS, TYPE_MS, TYPE_DELAY_MS, VERSION_MS, VERSION_DELAY_MS, CURSOR_DELAY_MS, FADE_OUT_MS } = MOTION.SPLASH;
  const entrance = Math.max(LOGO_MS, TYPE_DELAY_MS + TYPE_MS, VERSION_DELAY_MS + VERSION_MS);
  assert.ok(entrance <= 800, "SPL-01");
  assert.ok(CURSOR_DELAY_MS >= entrance, "the cursor blinks once the entrance is over");
  assert.ok(SPLASH.MAX_MS <= 2000, "SPL-03");
  assert.ok(FADE_OUT_MS <= 250, "SPL-05");
});

test("over the splash, Esc only closes it and every other key goes on to the shell", () => {
  assert.equal(splashKey({ key: "Escape" }), "swallow");
  assert.equal(splashKey({ key: "Escape", isComposing: true }), "deliver", "an input method's Esc is its own");
  assert.equal(splashKey({ key: "l" }), "deliver");
  assert.equal(splashKey({ key: "Enter" }), "deliver");
});
