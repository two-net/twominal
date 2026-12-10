import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { test } from "node:test";

import { CHANGES, createSettingsStore } from "../../src/js/settings-store.js";

const INIT = {
  settings: { smartCommandLine: true, font: { family: "Cascadia Code", size: 13 }, abbreviations: { gco: "git checkout" } },
  appearance: { theme: "dark", motion: "full" },
  keymap: [{ id: "new-tab", accelerator: "CmdOrCtrl+T" }],
  keyboardLayout: { KeyB: ["b", "B"] },
};

test("the store starts with the window's values", () => {
  const store = createSettingsStore(INIT);
  assert.equal(store.settings, INIT.settings);
  assert.equal(store.appearance, INIT.appearance);
  assert.equal(store.keymap, INIT.keymap);
  assert.equal(store.keyboardLayout, INIT.keyboardLayout);
});

test("a watch hears only changes to its slice, with what it was before (ARC-06)", () => {
  const store = createSettingsStore(INIT);
  const heard = [];
  store.watch((state) => state.settings.font, (next, previous) => heard.push(["font", next, previous]));
  store.watch((state) => state.settings.smartCommandLine, (next, previous) => heard.push(["scl", next, previous]));

  store.update({ settings: { ...INIT.settings, abbreviations: {} } });
  assert.deepEqual(heard, [], "neither slice changed");

  // A new object with the same values is no change.
  store.update({ settings: { ...INIT.settings, font: { ...INIT.settings.font } } });
  assert.deepEqual(heard, []);

  store.update({ settings: { ...INIT.settings, smartCommandLine: false, font: { family: "Menlo", size: 13 } } });
  assert.deepEqual(heard, [
    ["font", { family: "Menlo", size: 13 }, { family: "Cascadia Code", size: 13 }],
    ["scl", false, true],
  ]);
});

test("watches hear a change in the order they were made, once the whole state has changed", () => {
  const store = createSettingsStore(INIT);
  const order = [];
  store.watch((state) => state.settings, () => order.push(["first", store.settings.smartCommandLine]));
  store.watch((state) => state.settings.smartCommandLine, () => order.push(["second", store.settings.smartCommandLine]));
  store.update({ settings: { ...INIT.settings, smartCommandLine: false } });
  assert.deepEqual(order, [
    ["first", false],
    ["second", false],
  ]);
});

test("a watch stops when asked, even from inside a change", () => {
  const store = createSettingsStore(INIT);
  let count = 0;
  const stop = store.watch((state) => state.keymap, () => count++);
  store.update({ keymap: [] });
  stop();
  store.update({ keymap: [{ id: "find" }] });
  assert.equal(count, 1);

  let later = 0;
  const stopLater = store.watch((state) => state.keymap, () => later++);
  store.watch((state) => state.keymap, () => stopLater());
  store.update({ keymap: [{ id: "a" }] });
  store.update({ keymap: [{ id: "b" }] });
  assert.equal(later, 1, "it heard the change that stopped it, and no more");
});

test("the backend's four kinds of change each replace their part of the state", () => {
  const store = createSettingsStore(INIT);
  const listeners = new Map();
  store.connect((event, handler) => listeners.set(event, handler));
  assert.deepEqual([...listeners.keys()].sort(), Object.keys(CHANGES).sort());

  const seen = [];
  store.watch((state) => state.appearance.theme, (theme) => seen.push(theme));
  listeners.get("appearance-changed")({ payload: { theme: "light", motion: "full" } });
  listeners.get("keyboard-layout-changed")({ payload: { KeyB: ["x", "X"] } });
  listeners.get("keymap-changed")({ payload: [] });
  listeners.get("settings-changed")({ payload: { smartCommandLine: false } });
  assert.deepEqual(seen, ["light"]);
  assert.deepEqual(store.keyboardLayout, { KeyB: ["x", "X"] });
  assert.deepEqual(store.keymap, []);
  assert.deepEqual(store.settings, { smartCommandLine: false });
});

test("only the store and the Settings window hear the backend's settings changes (ARC-06)", () => {
  // The Settings window shows every setting, so it fetches them all again on any change.
  const hearers = new Set(["settings-store.js", "settings-window.js"]);
  const dir = new URL("../../src/js/", import.meta.url);
  for (const name of readdirSync(dir).filter((file) => file.endsWith(".js"))) {
    if (hearers.has(name)) continue;
    const source = readFileSync(new URL(name, dir), "utf8");
    for (const event of Object.keys(CHANGES)) {
      assert.ok(!source.includes(`"${event}"`), `${name} names "${event}"`);
    }
  }
});
