import assert from "node:assert/strict";
import { test } from "node:test";

import { applyAppearance } from "../../src/js/appearance.js";
import { changeAppearance } from "../../src/js/motion.js";

/** A stand-in for the root element: data attributes and inline custom properties. */
function fakeRoot(dataset = {}) {
  const properties = new Map();
  return {
    dataset,
    properties,
    style: {
      setProperty: (name, value) => properties.set(name, value),
      getPropertyValue: (name) => properties.get(name) ?? "",
    },
  };
}

/** A stand-in for the document that records cross-fades and runs their update at once. */
function fakeDocument() {
  const doc = { fades: 0 };
  doc.startViewTransition = (update) => {
    doc.fades += 1;
    update();
  };
  return doc;
}

const DARK = {
  theme: "dark",
  motion: "full",
  contrast: "normal",
  colors: { "term-bg": "#16181d", "ansi-1": "#f0717a" },
};
const LIGHT = {
  theme: "light",
  motion: "full",
  contrast: "normal",
  colors: { "term-bg": "#f6f7f9", "ansi-1": "#c4323f" },
};

test("the effective appearance becomes data attributes on the root", () => {
  const root = fakeRoot();
  applyAppearance(root, { theme: "light", motion: "reduced", contrast: "more" });
  assert.deepEqual(root.dataset, { theme: "light", motion: "reduced", contrast: "more" });

  applyAppearance(root, { theme: "dark", motion: "full", contrast: "normal" });
  assert.deepEqual(root.dataset, { theme: "dark", motion: "full", contrast: "normal" });
});

test("a running screen reader becomes data-screen-reader, and switches without a cross-fade (USA-05)", () => {
  const root = fakeRoot();
  const doc = fakeDocument();
  applyAppearance(root, { ...DARK, screenReader: "off" });
  changeAppearance(root, { ...DARK, screenReader: "on" }, doc);
  assert.equal(root.dataset.screenReader, "on");
  assert.equal(doc.fades, 0, "VoiceOver starting doesn't change the look");
});

test("the theme's colours become custom properties on the root", () => {
  const root = fakeRoot();
  applyAppearance(root, DARK);
  assert.equal(root.style.getPropertyValue("--term-bg"), "#16181d");
  assert.equal(root.style.getPropertyValue("--ansi-1"), "#f0717a");
  applyAppearance(root, LIGHT);
  assert.equal(root.style.getPropertyValue("--term-bg"), "#f6f7f9");
});

test("missing values leave the current attributes alone", () => {
  const root = fakeRoot({ theme: "dark", motion: "full", contrast: "normal" });
  applyAppearance(root, { theme: "light" });
  assert.deepEqual(root.dataset, { theme: "light", motion: "full", contrast: "normal" });
  applyAppearance(root, undefined);
  assert.deepEqual(root.dataset, { theme: "light", motion: "full", contrast: "normal" });
});

test("a new theme cross-fades the window", () => {
  const root = fakeRoot();
  const doc = fakeDocument();
  applyAppearance(root, DARK);
  changeAppearance(root, LIGHT, doc);
  assert.equal(doc.fades, 1);
  assert.equal(root.dataset.theme, "light");
  assert.equal(root.style.getPropertyValue("--term-bg"), "#f6f7f9");

  changeAppearance(root, { ...LIGHT, contrast: "more" }, doc);
  assert.equal(doc.fades, 2, "a contrast change is a new look too");
  changeAppearance(root, { ...LIGHT, contrast: "more", colors: { "term-bg": "#000000" } }, doc);
  assert.equal(doc.fades, 3, "so is an overridden colour");
});

test("reduced motion switches the theme at once", () => {
  const root = fakeRoot();
  const doc = fakeDocument();
  applyAppearance(root, DARK);
  changeAppearance(root, { ...LIGHT, motion: "reduced" }, doc);
  assert.equal(doc.fades, 0);
  assert.equal(root.dataset.theme, "light");
  assert.equal(root.dataset.motion, "reduced");
});

test("with animations off, or out of sight, the theme switches at once", () => {
  const root = fakeRoot();
  const doc = fakeDocument();
  applyAppearance(root, DARK);
  changeAppearance(root, { ...LIGHT, motion: "off" }, doc);
  assert.equal(doc.fades, 0);
  assert.equal(root.dataset.theme, "light");
  assert.equal(root.dataset.motion, "off");

  doc.hidden = true;
  changeAppearance(root, DARK, doc);
  assert.equal(doc.fades, 0, "a hidden window doesn't cross-fade (ANI-06)");
  assert.equal(root.dataset.theme, "dark");
});

test("only a change of look fades", () => {
  const root = fakeRoot();
  const doc = fakeDocument();
  applyAppearance(root, DARK);
  changeAppearance(root, { ...DARK }, doc);
  assert.equal(doc.fades, 0, "nothing changed");
  changeAppearance(root, { ...DARK, motion: "reduced" }, doc);
  changeAppearance(root, DARK, doc);
  assert.equal(doc.fades, 0, "Reduce Motion going on or off is not a new look");
  assert.equal(root.dataset.motion, "full");
});

test("a webview without cross-fades switches at once", () => {
  const root = fakeRoot();
  applyAppearance(root, DARK);
  changeAppearance(root, LIGHT, {});
  assert.equal(root.dataset.theme, "light");
  assert.equal(root.style.getPropertyValue("--term-bg"), "#f6f7f9");
});
