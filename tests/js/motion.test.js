import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { test } from "node:test";

import { MOTION, entrance, finishFinite, keyframesFor, motionLevel, now, watchVisibility } from "../../src/js/motion.js";

const FULL = [{ transform: "translateY(4px)" }, { transform: "none" }];
const FADE = [{ opacity: 0 }, { opacity: 1 }];

test("full motion moves, reduced only fades, off plays nothing (ANI-05)", () => {
  assert.equal(keyframesFor("full", { full: FULL, reduced: FADE }), FULL);
  assert.equal(keyframesFor("reduced", { full: FULL, reduced: FADE }), FADE);
  assert.equal(keyframesFor("reduced", { full: FULL }), null, "movement with no fade to stand in");
  assert.equal(keyframesFor("off", { full: FULL, reduced: FADE }), null);
});

test("the motion level comes from the root, full unless it says otherwise", () => {
  const reduce = (matches) => (query) => ({ matches: matches && query === "(prefers-reduced-motion: reduce)" });
  assert.equal(motionLevel({ dataset: { motion: "reduced" } }), "reduced");
  assert.equal(motionLevel({ dataset: { motion: "off" } }), "off");
  assert.equal(motionLevel({ dataset: { motion: "full" } }), "full");
  assert.equal(motionLevel({ dataset: { motion: "full" } }, reduce(true)), "full", "the setting can ask for full motion");
  assert.equal(motionLevel({ dataset: {} }), "full");
  assert.equal(motionLevel({ dataset: {} }, reduce(false)), "full");
  // USA-04: should the level ever be missing, the OS's Reduce Motion still holds.
  assert.equal(motionLevel({ dataset: {} }, reduce(true)), "off");
});

test("every duration lasts 100–300 ms (ANI-02)", () => {
  // A delay is a wait before something shows, not how long it takes to.
  for (const [name, value] of Object.entries(MOTION)) {
    if (!name.endsWith("_MS") || name.endsWith("_DELAY_MS")) continue;
    assert.ok(value >= 100 && value <= 300, `${name} = ${value}`);
  }
});

test("the clock is the document's timeline", () => {
  globalThis.document = { timeline: { currentTime: 1234.5 } };
  try {
    assert.equal(now(), 1234.5);
  } finally {
    delete globalThis.document;
  }
  // Without one, as here, the page's own time.
  assert.ok(now() > 0);
});

test("an entrance has played once its animations that end have", async () => {
  const animation = (iterations, settle = "pending") => {
    const finished =
      settle === "done" ? Promise.resolve() : settle === "cancelled" ? Promise.reject(new Error("AbortError")) : new Promise(() => {});
    return { effect: { getTiming: () => ({ iterations }) }, finished };
  };
  const played = async (animations) => {
    let done = false;
    const element = { getAnimations: (options) => (assert.deepEqual(options, { subtree: true }), animations) };
    entrance(element).then(() => (done = true));
    await new Promise((resolve) => setImmediate(resolve));
    return done;
  };
  assert.equal(await played([]), true, "nothing to play");
  assert.equal(await played([animation(1, "done"), animation(Infinity)]), true, "a blink never ends, and isn't waited for");
  assert.equal(await played([animation(1, "done"), animation(1)]), false, "one still playing");
  assert.equal(await played([animation(1, "cancelled")]), true, "one cancelled counts as played");
  assert.equal(await played(undefined), true);
});

/** A stand-in for an animation that records how it ended. */
function fakeAnimation(iterations) {
  return {
    effect: { getTiming: () => ({ iterations }) },
    finished: false,
    finish() {
      if (this.effect === null) throw new Error("InvalidStateError");
      this.finished = true;
    },
  };
}

test("going out of sight finishes animations that end, and leaves endless ones (ANI-06)", () => {
  const fade = fakeAnimation(1);
  const blink = fakeAnimation(Infinity);
  const broken = { ...fakeAnimation(1), effect: null };
  finishFinite([fade, blink, broken]);
  assert.equal(fade.finished, true);
  assert.equal(blink.finished, false);
});

test("the root says while the window can't be seen", () => {
  const listeners = [];
  const running = fakeAnimation(1);
  const doc = {
    hidden: false,
    documentElement: { dataset: {} },
    addEventListener: (type, listener) => listeners.push([type, listener]),
    getAnimations: () => [running],
  };
  watchVisibility(doc);
  assert.equal(listeners[0][0], "visibilitychange");
  assert.equal("hidden" in doc.documentElement.dataset, false);

  doc.hidden = true;
  listeners[0][1]();
  assert.equal(doc.documentElement.dataset.hidden, "");
  assert.equal(running.finished, true);

  doc.hidden = false;
  listeners[0][1]();
  assert.equal("hidden" in doc.documentElement.dataset, false);
});

// The stylesheet's animations and transitions keep to ANI-02 too.

const css = readFileSync(new URL("../../src/styles.css", import.meta.url), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");

/** Splits at commas outside parentheses. */
function splitTop(value, separator) {
  const parts = [];
  let depth = 0;
  let current = "";
  for (const char of value) {
    if (char === "(") depth++;
    if (char === ")") depth--;
    if (depth === 0 && (separator === " " ? /\s/.test(char) : char === separator)) {
      if (current.trim()) parts.push(current.trim());
      current = "";
    } else {
      current += char;
    }
  }
  if (current.trim()) parts.push(current.trim());
  return parts;
}

const rules = [...css.matchAll(/([^{}]+)\{([^{}]*)\}/g)].map(([, selector, body]) => ({
  selector: selector.trim(),
  declarations: body
    .split(";")
    .map((declaration) => declaration.split(":"))
    .filter((parts) => parts.length >= 2)
    .map(([property, ...value]) => [property.trim(), value.join(":").replace("!important", "").trim()]),
}));

const tokens = new Map(
  rules.filter((rule) => rule.selector === ":root").flatMap((rule) => rule.declarations),
);

/** A time in ms, from a literal or a token that holds one, else null. */
function timeMs(token) {
  const name = token.match(/^var\((--[\w-]+)\)$/)?.[1];
  const value = name ? tokens.get(name) : token;
  const time = value?.match(/^(\d*\.?\d+)(ms|s)$/);
  if (!time) return null;
  return Number(time[1]) * (time[2] === "s" ? 1000 : 1);
}

test("every animation and transition in the styles lasts 100–300 ms (ANI-02)", () => {
  let checked = 0;
  for (const { selector, declarations } of rules) {
    // The splash has its own timing (SPL-01), and a blink is a period, not a change.
    if (/splash|wordmark/.test(selector)) continue;
    for (const [property, value] of declarations) {
      if (!/^(animation|transition)(-duration)?$/.test(property)) continue;
      if (/cursor-blink/.test(value) || value === "none") continue;
      for (const item of splitTop(value, ",")) {
        const duration = splitTop(item, " ").map(timeMs).find((time) => time !== null);
        if (duration === undefined) continue;
        checked++;
        // A zero duration is an instant switch, as with Animations off.
        assert.ok(duration === 0 || (duration >= 100 && duration <= 300), `${selector} { ${property}: ${value} }`);
      }
    }
  }
  assert.ok(checked > 10, `checked ${checked} durations`);
});

test("the cursor blinks every 1.1 s, fifty blinks to an iteration (PERF-08)", () => {
  // Lit at even percentages and dimmed at odd ones, so each blink is 2% of the cycle.
  const stops = (opacity) =>
    rules
      .filter((rule) => rule.declarations.some(([property, value]) => property === "opacity" && value === opacity))
      .flatMap((rule) => rule.selector.split(",").map((stop) => stop.trim()))
      .filter((stop) => /^\d+%$/.test(stop))
      .map((stop) => Number.parseInt(stop, 10));
  const lit = stops("1").filter((stop) => stop % 2 === 0);
  const dimmed = stops("0.15");
  assert.deepEqual(lit, Array.from({ length: 51 }, (_, i) => i * 2));
  assert.deepEqual(dimmed, Array.from({ length: 50 }, (_, i) => i * 2 + 1));
  assert.equal(timeMs("var(--blink-cycle)") / 50, 1100);
});

/** The value in motion.js a token of the styles mirrors: `--motion-enter` is `MOTION.ENTER_MS`. */
function mirrored(token) {
  const name = (rest) => `${rest.replaceAll("-", "_").toUpperCase()}_MS`;
  const [, group, rest] = /^--(motion|blink|splash|ease)-([\w-]+)$/.exec(token) ?? [];
  if (group === "motion") return MOTION[name(rest)];
  if (group === "blink") return MOTION.BLINK[name(rest)];
  if (group === "splash") return MOTION.SPLASH[name(rest)];
  if (group === "ease") return MOTION[`EASE_${rest.toUpperCase()}`];
  return undefined;
}

/** Tokens set on an element as it is drawn, rather than in the styles. */
const DRAWN = new Set(["--suggestion-age"]);

const timed = (property) => /^(animation|transition)(-[\w-]+)?$/.test(property);

test("every animation and transition takes its times from a token, the one clock's (§6)", () => {
  const settingsCss = readFileSync(new URL("../../src/settings.css", import.meta.url), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
  let checked = 0;
  for (const [sheet, text] of [["styles.css", css], ["settings.css", settingsCss]]) {
    for (const [, selector, body] of text.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
      for (const declaration of body.split(";")) {
        const [property, ...value] = declaration.split(":");
        if (!timed(property.trim())) continue;
        checked++;
        for (const [literal, number] of value.join(":").matchAll(/(?<![\w-])(\d*\.?\d+)m?s\b/g)) {
          assert.equal(Number(number), 0, `${sheet}: ${selector.trim()} { ${declaration.trim()} } says ${literal}`);
        }
      }
    }
  }
  assert.ok(checked > 30, `checked ${checked} declarations`);
});

test("the styles' motion tokens are defined, each the value motion.js has (§6)", () => {
  const used = new Set();
  for (const { declarations } of rules) {
    for (const [property, value] of declarations) {
      if (!timed(property)) continue;
      for (const [, token] of value.matchAll(/var\((--[\w-]+)/g)) used.add(token);
    }
  }
  assert.ok(used.size > 15, `found ${used.size} tokens`);
  for (const token of used) {
    if (DRAWN.has(token)) continue;
    assert.ok(tokens.has(token), `${token} is defined on the root`);
  }
  for (const [token, value] of tokens) {
    const expected = mirrored(token);
    if (expected === undefined) {
      assert.ok(!/^--(motion|blink|splash|ease)-/.test(token), `${token} has no value in motion.js`);
      continue;
    }
    if (typeof expected === "string") assert.equal(value, expected, token);
    else assert.equal(timeMs(`var(${token})`), expected, token);
  }
});
// Keyframes that move or resize something, rather than only fade it.
const MOVING = /\b(transform|translate|scale|rotate|width|height|left|right|top|bottom|clip-path)\s*:/;

const keyframes = new Map(
  [...css.matchAll(/@keyframes\s+([\w-]+)\s*\{((?:[^{}]*\{[^{}]*\})*\s*)\}/g)].map(([, name, body]) => [name, body]),
);

/** The keyframes a rule's animation plays, if any. */
function animationName(rule) {
  const declaration = rule.declarations.find(([property]) => property === "animation" || property === "animation-name");
  return declaration ? splitTop(declaration[1], " ").find((part) => keyframes.has(part)) ?? null : null;
}

const REDUCED = ':root[data-motion="reduced"] ';

test("everything that moves only fades, or stays still, with reduced motion (USA-04)", () => {
  const moving = [...keyframes].filter(([, body]) => MOVING.test(body)).map(([name]) => name);
  assert.ok(moving.includes("tab-in") && moving.includes("dialog-in"), `found ${moving}`);
  const overridden = new Set(
    rules
      .filter((rule) => rule.declarations.some(([property]) => property === "animation" || property === "animation-name"))
      .flatMap((rule) => splitTop(rule.selector, ","))
      .filter((selector) => selector.startsWith(REDUCED))
      .map((selector) => selector.slice(REDUCED.length)),
  );
  const users = rules.filter((rule) => moving.includes(animationName(rule)) && !rule.selector.includes("data-motion"));
  assert.ok(users.length >= 5, "the rules that play moving keyframes are found");
  for (const rule of users) {
    for (const selector of splitTop(rule.selector, ",")) {
      assert.ok(overridden.has(selector), `${selector} plays ${animationName(rule)} with reduced motion too`);
    }
  }
});

test("the Settings window's styles add no motion of their own (USA-04)", () => {
  const settingsCss = readFileSync(new URL("../../src/settings.css", import.meta.url), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
  assert.doesNotMatch(settingsCss, /\b(animation|transition)[\w-]*\s*:/);
  assert.doesNotMatch(settingsCss, /@keyframes/);
});

test("without its motion level, the page still honours Reduce Motion (USA-04)", () => {
  assert.match(css, /@media \(prefers-reduced-motion: reduce\)\s*\{\s*:root:not\(\[data-motion\]\) \*/);
  assert.ok(rules.some((rule) => rule.selector.includes(":root:not([data-motion]) *")));
});

test("animations off and out of sight have rules of their own (ANI-05, ANI-06)", () => {
  assert.ok(rules.some((rule) => rule.selector.includes(':root[data-motion="off"] *')));
  assert.ok(rules.some((rule) => rule.selector.includes(":root[data-hidden] *")));
});

// Every animation goes through motion.js, on the document's timeline (§6).

const scripts = new URL("../../src/js/", import.meta.url);
const sources = readdirSync(scripts)
  .filter((name) => name.endsWith(".js"))
  .map((name) => [name, readFileSync(new URL(name, scripts), "utf8")]);

test("only motion.js starts animations and cross-fades", () => {
  for (const [name, source] of sources) {
    if (name === "motion.js") continue;
    assert.doesNotMatch(source, /\.animate\(/, name);
    assert.doesNotMatch(source, /startViewTransition/, name);
  }
});

/** The text of each call to `fn`, from its name to its closing parenthesis. */
function callsTo(source, fn) {
  const calls = [];
  for (const match of source.matchAll(new RegExp(`\\b${fn}\\(`, "g"))) {
    let depth = 0;
    let end = match.index;
    for (; end < source.length; end++) {
      if (source[end] === "(") depth++;
      if (source[end] === ")" && --depth === 0) break;
    }
    calls.push(source.slice(match.index, end + 1));
  }
  return calls;
}

test("no timer waits for an animation to end", () => {
  let calls = 0;
  for (const [name, source] of sources) {
    for (const call of [...callsTo(source, "setTimeout"), ...callsTo(source, "setInterval")]) {
      calls++;
      assert.doesNotMatch(call, /\bMOTION\./, `${name}: ${call}`);
    }
  }
  assert.ok(calls > 5, `found ${calls} timers`);
});

test("drawing and the splash tell time by the timeline, not the page's own clock", () => {
  for (const [name, source] of sources) {
    if (!["terminal-view.js", "splash.js", "motion.js"].includes(name)) continue;
    const rest = name === "motion.js" ? source.replace(/export function now\(\) \{[^}]*\}/, "") : source;
    assert.doesNotMatch(rest, /performance\.now/, name);
  }
});
