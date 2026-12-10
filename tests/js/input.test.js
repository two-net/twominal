// Where every input event goes (§6 rule 1, input.js), as tables. They were written from the
// listeners main.js had before routing moved here, so the router decides as they did.

import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { test } from "node:test";

import {
  editsLine,
  holdInput,
  keymapFor,
  lineTarget,
  routeKey,
  routePaste,
  routePress,
  routeText,
  routeWheel,
  tabTarget,
} from "../../src/js/input.js";
import { MOUSE } from "../../src/js/mouse.js";
import { MODE } from "../../src/js/terminal-view.js";

/** A tab whose shell waits at its prompt, with `fields` changed. */
const tab = (fields = {}) => ({
  session: 1,
  ready: true,
  exited: false,
  failed: false,
  commandLineOff: false,
  line: { state: "prompt" },
  copy: null,
  entering: null,
  completion: null,
  search: null,
  vim: null,
  view: { mode: 0 },
  ...fields,
});

const KEYMAP = [
  { id: "show-next-tab", accelerator: "Ctrl+Tab", kind: "custom" },
  { id: "show-prev-tab", accelerator: "Ctrl+Shift+Tab", kind: "custom" },
  { id: "new-tab", accelerator: "CmdOrCtrl+T", kind: "custom" },
  { id: "find-next", accelerator: "Ctrl+Enter", kind: "custom" },
  { id: "editor", accelerator: "Alt+KeyE", kind: "custom" },
  { id: "complete", accelerator: null, kind: "key" },
];

/** The window as a key press finds it, with `fields` changed. */
const snapshot = (fields = {}) => ({
  splash: false,
  dragging: false,
  dialog: false,
  focus: "input",
  keymap: KEYMAP,
  options: { leftOptionKey: "character", rightOptionKey: "character" },
  optionDown: { AltLeft: false, AltRight: false },
  composing: false,
  composeKeydowns: 0,
  tab: tab(),
  sclOn: true,
  ...fields,
});

/** A key press: `key`, with `fields` such as modifiers changed. */
const press = (key, fields = {}) => ({
  key,
  code: /^[a-z]$/.test(key) ? `Key${key.toUpperCase()}` : key,
  keyCode: 0,
  isComposing: false,
  ctrlKey: false,
  altKey: false,
  shiftKey: false,
  metaKey: false,
  ...fields,
});

/** Checks each row's route has the fields it expects, and no other of the optional ones. */
function checkRoutes(rows) {
  const optional = ["splash", "zoom", "refocus", "terminal", "compose", "menu"];
  for (const [name, event, window, expected] of rows) {
    const route = routeKey(event, window);
    const shown = { to: route.to };
    for (const field of optional) if (route[field] !== undefined) shown[field] = route[field];
    const wanted = { terminal: TAB_TARGETS.has(expected.to) || undefined, ...expected };
    for (const field of Object.keys(wanted)) if (wanted[field] === undefined) delete wanted[field];
    assert.deepEqual(shown, wanted, name);
  }
}

const TAB_TARGETS = new Set(["copy", "held", "commandLine", "program", "compose"]);

test("a tab's keys and text go to copy mode, are held, edit the line, or go to the program (§6)", () => {
  const rows = [
    ["at the prompt", tab(), true, "commandLine"],
    ["copy mode, even at the prompt", tab({ copy: {} }), true, "copy"],
    ["copy mode, even while ↩ waits", tab({ copy: {}, entering: { held: [] } }), true, "copy"],
    ["while ↩ waits to hear what became of the command", tab({ entering: { held: [] } }), true, "held"],
    ["the smart command line off", tab(), false, "program"],
    ["the smart command line off for the tab", tab({ commandLineOff: true }), true, "program"],
    ["a program running", tab({ line: { state: "busy" } }), true, "program"],
    ["the shell's own line editor has the line", tab({ line: { state: "native" } }), true, "program"],
    ["a plain terminal, such as ssh", tab({ line: { state: "unavailable" } }), true, "program"],
    ["the shell starting", tab({ ready: false, line: { state: "starting" } }), true, "program"],
    ["no session yet", tab({ session: null }), true, "program"],
    ["the shell exited", tab({ exited: true }), true, "program"],
    ["the shell didn't start", tab({ failed: true }), true, "program"],
    ["no tab", null, true, "program"],
  ];
  for (const [name, which, sclOn, expected] of rows) assert.equal(tabTarget(which, sclOn), expected, name);
  assert.equal(editsLine(tab({ copy: {} }), true), true, "copy mode over a line still being edited");
  assert.equal(editsLine(tab({ entering: { held: [] } }), true), true);
});

test("the command line's keys are Vim's or the standard ones, only while it is on (VIM-01, ARC-04)", () => {
  assert.equal(keymapFor(tab(), { smartCommandLine: true, commandLineEditing: "standard" }), "standard");
  assert.equal(keymapFor(tab(), { smartCommandLine: true, commandLineEditing: "vim" }), "vim");
  assert.equal(keymapFor(tab(), { smartCommandLine: false, commandLineEditing: "vim" }), null);
  assert.equal(keymapFor(tab({ commandLineOff: true }), { smartCommandLine: true, commandLineEditing: "vim" }), null);
  // Wherever the shell stands: Vim's mode lasts from prompt to prompt.
  assert.equal(keymapFor(tab({ line: { state: "busy" } }), { smartCommandLine: true, commandLineEditing: "vim" }), "vim");
});

test("over the splash, a key closes it; Esc does nothing else (SPL-04)", () => {
  const over = (fields = {}) => snapshot({ splash: true, ...fields });
  const starting = tab({ ready: false, line: { state: "starting" } });
  checkRoutes([
    ["a letter goes on to the shell", press("l"), over(), { splash: true, to: "commandLine" }],
    ["held for a shell still starting", press("l"), over({ tab: starting }), { splash: true, to: "program" }],
    ["Esc only closes it", press("Escape"), over(), { splash: true, to: "swallow" }],
    ["even while a tab is dragged", press("Escape"), over({ dragging: true }), { splash: true, to: "swallow" }],
    [
      "an input method's Esc stays with the input method",
      press("Escape", { isComposing: true, keyCode: 229 }),
      over({ composing: true }),
      { splash: true, to: "compose", compose: "count" },
    ],
    ["↩ goes on too", press("Enter"), over(), { splash: true, to: "commandLine" }],
    ["a modifier closes it too", press("Shift", { code: "ShiftLeft", shiftKey: true }), over(), { splash: true, to: "commandLine" }],
    ["⌘V pastes", press("v", { metaKey: true }), over(), { splash: true, to: "commandLine" }],
    ["a dialog over it keeps its keys", press("a"), over({ dialog: true }), { splash: true, to: "dialog" }],
  ]);
  // Without a splash, Esc is the tab's.
  checkRoutes([["Esc after the splash", press("Escape"), snapshot(), { to: "commandLine" }]]);
});

test("Esc puts a dragged tab back, and nothing else hears it (USA-02)", () => {
  checkRoutes([
    ["Esc", press("Escape"), snapshot({ dragging: true }), { to: "drag" }],
    ["while composing too", press("Escape", { isComposing: true }), snapshot({ dragging: true }), { to: "drag" }],
    ["with the find field focused", press("Escape"), snapshot({ dragging: true, focus: "find" }), { to: "drag" }],
    ["other keys go on", press("a"), snapshot({ dragging: true }), { to: "commandLine" }],
  ]);
});

test("⌘+ zooms in, as ⌘= does, wherever the keyboard is (TERM-15)", () => {
  const plus = press("+", { code: "Equal", shiftKey: true, metaKey: true });
  const unshifted = press("=", { code: "Equal", shiftKey: true, metaKey: true });
  checkRoutes([
    ["in the terminal, which hears it too", plus, snapshot(), { zoom: true, to: "commandLine" }],
    ["WebKit reporting the unshifted key", unshifted, snapshot(), { zoom: true, to: "commandLine" }],
    ["in the find field", plus, snapshot({ focus: "find" }), { zoom: true, to: "field" }],
    ["with a dialog open", plus, snapshot({ dialog: true }), { zoom: true, to: "dialog" }],
    ["with focus elsewhere", plus, snapshot({ focus: "other" }), { zoom: true, to: "none" }],
    ["not with ⌥", press("+", { metaKey: true, altKey: true }), snapshot(), { to: "commandLine" }],
    ["not ⌘=, the menu's own", press("=", { code: "Equal", metaKey: true }), snapshot(), { to: "commandLine" }],
  ]);
});

test("while a dialog asks something, it has every key", () => {
  for (const event of [press("a"), press("Enter"), press("Tab", { ctrlKey: true }), press("v", { metaKey: true })]) {
    checkRoutes([[event.key, event, snapshot({ dialog: true }), { to: "dialog" }]]);
    checkRoutes([[event.key, event, snapshot({ dialog: true, focus: "other" }), { to: "dialog" }]]);
  }
});

test("⌃⇥ shows the next tab from the terminal, the find bar and the error view (USA-02)", () => {
  const next = press("Tab", { ctrlKey: true });
  checkRoutes([
    ["from the terminal", next, snapshot(), { to: "menu", menu: "show-next-tab", terminal: true }],
    ["from a program", next, snapshot({ tab: tab({ line: { state: "busy" } }) }), { to: "menu", menu: "show-next-tab", terminal: true }],
    ["in copy mode", next, snapshot({ tab: tab({ copy: {} }) }), { to: "menu", menu: "show-next-tab", terminal: true }],
    ["from the find field", next, snapshot({ focus: "find" }), { to: "menu", menu: "show-next-tab" }],
    ["from the error view", next, snapshot({ focus: "failure" }), { to: "menu", menu: "show-next-tab" }],
    [
      "from elsewhere, taking the keyboard back",
      next,
      snapshot({ focus: "other" }),
      { to: "menu", menu: "show-next-tab", refocus: true, terminal: true },
    ],
    ["unbound, it is the program's", next, snapshot({ keymap: [] }), { to: "commandLine" }],
    ["⌃⇧⇥", press("Tab", { ctrlKey: true, shiftKey: true }), snapshot(), { to: "menu", menu: "show-prev-tab", terminal: true }],
    // The find field steps through matches with ⌃↩, whatever it is bound to.
    ["the find field's own key", press("Enter", { ctrlKey: true }), snapshot({ focus: "find" }), { to: "field" }],
    ["the same key in the terminal", press("Enter", { ctrlKey: true }), snapshot(), { to: "menu", menu: "find-next", terminal: true }],
    ["Tab in the error view goes round its buttons", press("Tab"), snapshot({ focus: "failure" }), { to: "field" }],
    ["typing in the find field", press("a"), snapshot({ focus: "find" }), { to: "field" }],
    ["⌘ keys reach the menu by themselves", press("t", { metaKey: true }), snapshot(), { to: "commandLine" }],
  ]);
});

test("input methods and dead keys compose text through the input (TERM-12)", () => {
  const meta = { options: { leftOptionKey: "meta", rightOptionKey: "character" }, optionDown: { AltLeft: true, AltRight: false } };
  // ⌥E is bound to nothing here, but for the last rows.
  const keymap = KEYMAP.filter((binding) => binding.id !== "editor");
  const deadE = press("Dead", { code: "KeyE", altKey: true, keyCode: 229 });
  checkRoutes([
    [
      "a key while composing",
      press("a", { isComposing: true, keyCode: 229 }),
      snapshot({ keymap, composing: true, composeKeydowns: 1 }),
      { to: "compose", compose: "count" },
    ],
    ["the key that begins it", press("Dead", { code: "KeyE", keyCode: 229 }), snapshot({ keymap }), { to: "compose" }],
    ["a dead key with Option as Character", deadE, snapshot({ keymap }), { to: "compose" }],
    ["a dead key with Option as Meta sends Meta", deadE, snapshot({ keymap, ...meta }), { to: "commandLine", compose: "cancel" }],
    [
      "as the first key of a composition",
      { ...deadE, isComposing: true },
      snapshot({ keymap, ...meta, composing: true, composeKeydowns: 0 }),
      { to: "commandLine", compose: "cancel" },
    ],
    [
      "but not later in one",
      { ...deadE, isComposing: true },
      snapshot({ keymap, ...meta, composing: true, composeKeydowns: 1 }),
      { to: "compose", compose: "count" },
    ],
    [
      "a shortcut while composing is the input method's",
      press("Tab", { ctrlKey: true, isComposing: true }),
      snapshot({ composing: true }),
      { to: "compose", compose: "count" },
    ],
    ["a dead key that is a shortcut goes to the menu", deadE, snapshot(), { to: "menu", menu: "editor", terminal: true }],
    [
      "with Option as Meta too, its accent dropped",
      deadE,
      snapshot(meta),
      { to: "menu", menu: "editor", compose: "cancel", terminal: true },
    ],
  ]);
  // The Option key's own press counts: Option is Meta from then on.
  const option = press("Alt", { code: "AltLeft", altKey: true });
  const route = routeKey(option, snapshot({ options: meta.options }));
  assert.equal(route.optionAsMeta, true);
  assert.equal(route.terminal, true);
  assert.equal(routeKey(press("b", { altKey: true }), snapshot(meta)).optionAsMeta, true);
  assert.equal(routeKey(press("b", { altKey: true }), snapshot()).optionAsMeta, false);
});

test("⌘V pastes into the terminal from anywhere but a field; other ⌘ keys are the menu's", () => {
  const paste = press("v", { metaKey: true });
  checkRoutes([
    ["in the terminal, where the input takes the paste", paste, snapshot(), { to: "commandLine" }],
    ["from elsewhere, taking the keyboard back", paste, snapshot({ focus: "other" }), { to: "commandLine", refocus: true }],
    ["with ⇧ held", press("V", { code: "KeyV", metaKey: true, shiftKey: true }), snapshot({ focus: "other" }), { to: "commandLine", refocus: true }],
    ["in the find field, which takes it", paste, snapshot({ focus: "find" }), { to: "field" }],
    ["in the error view, which doesn't", paste, snapshot({ focus: "failure" }), { to: "field" }],
    ["⌘C from elsewhere", press("c", { metaKey: true }), snapshot({ focus: "other" }), { to: "none" }],
    ["typing from elsewhere", press("a"), snapshot({ focus: "other" }), { to: "commandLine", refocus: true }],
    ["↩ from elsewhere", press("Enter"), snapshot({ focus: "other", tab: tab({ line: { state: "busy" } }) }), { to: "program", refocus: true }],
  ]);
});

test("a key on the command line goes to the open menu, history search, Vim, or the line", () => {
  const vim = (taker) => ({ takes: () => taker });
  const rows = [
    ["Tab with the menu open", press("Tab"), tab({ completion: {} }), { to: "completion", action: { move: 1 } }],
    ["a letter with the menu open", press("a"), tab({ completion: {} }), { to: "line" }],
    ["↑ in history search", press("ArrowUp"), tab({ search: {} }), { to: "search", action: { move: -1 } }],
    ["the menu before Vim", press("Escape"), tab({ completion: {}, vim: vim("vim") }), { to: "completion", action: { close: true } }],
    ["Vim's Esc", press("Escape"), tab({ vim: vim("vim") }), { to: "vim" }],
    ["a letter Vim reads as typed", press("x"), tab({ vim: vim("text") }), { to: "text" }],
    ["a key Vim leaves alone", press("ArrowLeft"), tab({ vim: vim(null) }), { to: "line" }],
    ["the standard keys", press("ArrowLeft"), tab(), { to: "line" }],
  ];
  for (const [name, event, which, expected] of rows) assert.deepEqual(lineTarget(event, which), expected, name);
  // Vim hears whether Option is Meta, to tell typed text from keys.
  let heard = null;
  lineTarget(press("b", { altKey: true }), tab({ vim: { takes: (_, options) => (heard = options) } }), { optionAsMeta: true });
  assert.deepEqual(heard, { optionAsMeta: true });
});

test("typed text and pastes go where the tab's keys go; a typed line break is a paste (SEC-04)", () => {
  const at = (which, sclOn = true) => ({ tab: which, sclOn });
  assert.equal(routeText("ls", at(tab())), "commandLine");
  assert.equal(routeText("ls", at(tab(), false)), "program");
  assert.equal(routeText("ls", at(tab({ copy: {} }))), "copy");
  assert.equal(routeText("ls", at(tab({ entering: { held: [] } }))), "held");
  assert.equal(routeText("ls\nrm -rf x", at(tab())), "paste", "put in whole, as by a service");
  assert.equal(routeText("a\r", at(tab({ line: { state: "busy" } }))), "paste");
  assert.equal(routeText("", at(tab())), "none");
  assert.equal(routeText("ls", at(null)), "none");
  // A shell still starting holds the text, as the program's.
  assert.equal(routeText("ls", at(tab({ ready: false }))), "program");

  assert.equal(routePaste("a b", at(tab())), "commandLine");
  assert.equal(routePaste("a b", at(tab({ copy: {} }))), "copy", "into copy mode's search");
  assert.equal(routePaste("a b", at(tab({ entering: { held: [] } }))), "held");
  assert.equal(routePaste("a b", at(tab({ line: { state: "busy" } }))), "program");
  assert.equal(routePaste("a b", at(tab({ ready: false }))), "program", "held for the shell");
  assert.equal(routePaste("a b", at(tab({ exited: true }))), "none");
  assert.equal(routePaste("a b", at(tab({ failed: true }))), "none");
  assert.equal(routePaste("", at(tab())), "none");
  assert.equal(routePaste("a b", at(null)), "none");
});

test("a press opens a link, moves copy mode, goes to the program, places the cursor or selects", () => {
  const click = (fields = {}) => ({ button: 0, detail: 1, metaKey: false, shiftKey: false, altKey: false, ...fields });
  const on = (which, fields = {}) => ({ tab: which, sclOn: true, overlay: false, ...fields });
  const tracking = tab({ line: { state: "busy" }, view: { mode: MOUSE.CLICK } });
  const rows = [
    ["on an overlay", click(), on(tab(), { overlay: true }), "none"],
    ["without a session", click(), on(tab({ session: null })), "none"],
    ["⌘-click", click({ metaKey: true }), on(tab()), "link"],
    ["⌘ and another button", click({ metaKey: true, button: 2 }), on(tab()), "focus"],
    ["in copy mode", click(), on(tab({ copy: {} })), "copy"],
    ["⌘-click in copy mode", click({ metaKey: true }), on(tab({ copy: {} })), "link"],
    ["another button in copy mode", click({ button: 2 }), on(tab({ copy: {} })), "focus"],
    ["a program tracking the mouse", click(), on(tracking), "report"],
    ["its right button", click({ button: 2 }), on(tracking), "report"],
    ["a button it can't hear", click({ button: 3 }), on(tracking), "focus"],
    ["⇧ bypasses it", click({ shiftKey: true }), on(tracking), "select"],
    ["copy mode over it", click(), on(tab({ copy: {}, view: { mode: MOUSE.CLICK } })), "copy"],
    ["at the prompt", click(), on(tab()), "line"],
    ["a double click at the prompt", click({ detail: 2 }), on(tab()), "select"],
    ["⇧-click", click({ shiftKey: true }), on(tab()), "extend"],
    ["⌥-click", click({ altKey: true }), on(tab()), "select"],
    ["while ↩ waits", click(), on(tab({ entering: { held: [] } })), "select"],
    ["the smart command line off", click(), { ...on(tab()), sclOn: false }, "select"],
    ["a program not tracking the mouse", click(), on(tab({ line: { state: "busy" } })), "select"],
    ["the right button", click({ button: 2 }), on(tab()), "focus"],
  ];
  for (const [name, event, window, expected] of rows) assert.equal(routePress(event, window), expected, name);
});

test("the wheel scrolls smoothly, by lines, as arrows, or goes to the program", () => {
  const pixels = { deltaMode: 0, shiftKey: false };
  const lines = { deltaMode: 1, shiftKey: false };
  const on = (which, motion = "full") => ({ tab: which, motion });
  const tracking = tab({ view: { mode: MOUSE.CLICK } });
  const less = tab({ view: { mode: MODE.ALT_SCREEN | MOUSE.ALTERNATE_SCROLL } });
  const rows = [
    ["without a session", pixels, on(tab({ session: null })), "none"],
    ["a trackpad, full motion", pixels, on(tab()), "smooth"],
    ["a trackpad, reduced motion", pixels, on(tab(), "reduced"), "scroll"],
    ["a trackpad, no motion", pixels, on(tab(), "off"), "scroll"],
    ["a mouse wheel", lines, on(tab()), "scroll"],
    ["a program tracking the mouse", pixels, on(tracking), "report"],
    ["⇧ bypasses it", { ...pixels, shiftKey: true }, on(tracking), "smooth"],
    ["copy mode over it", pixels, on(tab({ copy: {}, view: { mode: MOUSE.CLICK } })), "smooth"],
    ["a full-screen program asking for arrows", pixels, on(less), "arrows"],
    ["copy mode over it", pixels, on(tab({ copy: {}, view: { mode: MODE.ALT_SCREEN | MOUSE.ALTERNATE_SCROLL } })), "scroll"],
    ["a full-screen program not asking", pixels, on(tab({ view: { mode: MODE.ALT_SCREEN } })), "scroll"],
  ];
  for (const [name, event, window, expected] of rows) assert.equal(routeWheel(event, window), expected, name);
});

test("AT-18: with the splash, animation, the smart command line and Vim off, it is a plain terminal (ARC-04)", () => {
  const settings = { smartCommandLine: false, commandLineEditing: "standard", showSplash: false, animations: "off" };
  const prompt = tab();
  const window = snapshot({ splash: false, sclOn: settings.smartCommandLine, tab: prompt });
  assert.equal(keymapFor(prompt, settings), null, "no keymap, so no Vim");
  assert.equal(keymapFor(prompt, { ...settings, commandLineEditing: "vim" }), null, "even with Vim's keys chosen");
  const keys = [
    press("a"),
    press("Enter"),
    press("Escape"),
    press("Tab"),
    press("c", { ctrlKey: true }),
    press("ArrowUp"),
    press("r", { ctrlKey: true }),
    press("v", { metaKey: true }),
  ];
  for (const key of keys) {
    const route = routeKey(key, window);
    assert.equal(route.to, "program", key.key);
    assert.equal(route.splash, undefined);
  }
  assert.equal(routeText("echo $((6*7))", window), "program");
  assert.equal(routePaste("echo a\necho b", window), "program");
  const click = { button: 0, detail: 1, metaKey: false, shiftKey: false, altKey: false };
  assert.equal(routePress(click, { ...window, overlay: false }), "select");
  assert.equal(routeWheel({ deltaMode: 0, shiftKey: false }, { tab: prompt, motion: "off" }), "scroll");
  assert.equal(routeWheel({ deltaMode: 1, shiftKey: false }, { tab: prompt, motion: "off" }), "scroll");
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

test("keys are heard in one place, and by the fields that keep their own (§6 rule 1)", () => {
  // Where `addEventListener("keydown", …)` may appear, and how often.
  const allowed = {
    "main.js": 1, // the router
    "find-bar.js": 1, // the find field's ↩, ⇧↩ and Esc
    "terminal-view.js": 1, // Tab round the error view's buttons
    "dialogs.js": 1, // ↩ on a shell to choose it
    "settings-window.js": 2, // the Settings window's own: its section tabs, and the menu's shortcuts
    "settings-editors.js": 1, // recording a shortcut, which takes every key first
  };
  const dir = new URL("../../src/js/", import.meta.url);
  for (const name of readdirSync(dir).filter((file) => file.endsWith(".js"))) {
    const source = readFileSync(new URL(name, dir), "utf8");
    const listeners = source.match(/addEventListener\(\s*["']keydown["']/g)?.length ?? 0;
    assert.equal(listeners, allowed[name] ?? 0, `${name} listens for keydown ${listeners} times`);
    assert.doesNotMatch(source, /\bonkeydown\b/, name);
  }
});
