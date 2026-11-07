import assert from "node:assert/strict";
import { test } from "node:test";

import { holdInput } from "../../src/js/keys.js";
import { SPLASH, splashCloseTime, splashKey } from "../../src/js/splash.js";

test("the splash stays for its entrance, then until the shell is ready, but never past 2 s", () => {
  const full = (readyAt) => splashCloseTime({ motion: "full", readyAt });
  assert.equal(full(120), SPLASH.ENTRANCE_MS, "a quick shell waits for the entrance");
  assert.equal(full(1300), 1300, "a slower shell is waited for");
  assert.equal(full(4000), SPLASH.MAX_MS);
  assert.equal(full(null), SPLASH.MAX_MS, "a shell still starting gets the indicator at 2 s");
});

test("with reduced motion or animations off the splash goes as soon as the shell is ready", () => {
  for (const motion of ["reduced", "off"]) {
    const close = (readyAt) => splashCloseTime({ motion, readyAt });
    assert.equal(close(120), 120, motion);
    assert.equal(close(0), 0, motion);
    assert.equal(close(null), SPLASH.MAX_MS, motion);
  }
});

test("the splash's timings stay within the SRS limits", () => {
  assert.ok(SPLASH.ENTRANCE_MS <= 800, "SPL-01");
  assert.ok(SPLASH.MAX_MS <= 2000, "SPL-03");
  assert.ok(SPLASH.FADE_MS <= 250, "SPL-05");
});

test("over the splash, Esc only closes it and every other key goes on to the shell", () => {
  assert.equal(splashKey({ key: "Escape" }), "swallow");
  assert.equal(splashKey({ key: "Escape", isComposing: true }), "deliver", "an input method's Esc is its own");
  assert.equal(splashKey({ key: "l" }), "deliver");
  assert.equal(splashKey({ key: "Enter" }), "deliver");
});

test("typing held for a starting shell joins up; pastes stay separate and in order", () => {
  const pending = [];
  holdInput(pending, { text: "l" });
  holdInput(pending, { text: "s" });
  holdInput(pending, { paste: "a b" });
  holdInput(pending, { paste: "c" });
  holdInput(pending, { text: "\r" });
  assert.deepEqual(pending, [{ text: "ls" }, { paste: "a b" }, { paste: "c" }, { text: "\r" }]);
});

test("held typing is copied, never shared with the caller's object", () => {
  const pending = [];
  const item = { text: "a" };
  holdInput(pending, item);
  holdInput(pending, { text: "b" });
  assert.equal(item.text, "a");
});
