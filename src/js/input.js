// Input routing (App and UI, §6 rule 1): every key, text typed, paste, press and wheel turn has
// exactly one destination, decided here. main.js has one listener for each kind of event: it takes
// a snapshot of the window, asks here where the event goes, and carries that out. These are plain
// functions of the event and the snapshot, tested without a window.
//
// A tab's keys and text go to copy mode while it is on, are held while ↩ waits to hear what became
// of the command (SCL-61), go to the smart command line while the shell waits at its prompt, and
// otherwise to the program (SCL-02). Before that: over the splash a key first closes it (SPL-04), a
// tab being dragged takes Esc, an open dialog or the find field keeps its keys, and a menu item's ⌃
// or ⌥ shortcut does what the item does (USA-02).
//
// Interface: tabTarget, editsLine, keymapFor, routeKey, lineTarget, routeText, routePaste,
// routePress, routeWheel, holdInput.

import { menuKeyAction } from "./completion-menu.js";
import { fieldKeyAction } from "./find-bar.js";
import { searchKeyAction } from "./history.js";
import { optionIsMeta } from "./keys.js";
import { MOUSE, tracksMouse } from "./mouse.js";
import { commandKey, menuKey } from "./shortcuts.js";
import { splashKey } from "./splash.js";
import { MODE } from "./terminal-view.js";

/**
 * A tab as routing reads it: the fields main.js keeps on each tab.
 *
 * @typedef {{
 *   session?: number|null, ready?: boolean, exited?: boolean, failed?: boolean,
 *   commandLineOff?: boolean, line?: {state: string}, copy?: object|null, entering?: object|null,
 *   completion?: object|null, search?: object|null, vim?: {takes: Function}|null,
 *   view?: {mode: number},
 * }} Tab
 */

/**
 * The keys the command line is edited with in `tab`: "vim", "standard", or null while the smart
 * command line is off, by the setting or for the tab (SCL-06). Vim's keys are only ever on with
 * the smart command line (VIM-01, ARC-04).
 *
 * @param {Tab|null|undefined} tab
 * @param {{smartCommandLine?: boolean, commandLineEditing?: string}} settings
 * @returns {"vim" | "standard" | null}
 */
export function keymapFor(tab, settings) {
  if (!settings.smartCommandLine || tab?.commandLineOff) return null;
  return settings.commandLineEditing === "vim" ? "vim" : "standard";
}

/**
 * Whether `tab`'s smart command line edits its line: the shell waits at its prompt, and the smart
 * command line is on, by the setting (`sclOn`) and for the tab (SCL-02, SCL-06).
 *
 * @param {Tab|null|undefined} tab
 * @param {boolean} sclOn
 */
export function editsLine(tab, sclOn) {
  return Boolean(
    tab?.session &&
      tab.ready &&
      !tab.exited &&
      !tab.failed &&
      sclOn &&
      !tab.commandLineOff &&
      tab.line?.state === "prompt",
  );
}

/**
 * Where keys and text for `tab` go (§6): copy mode while it is on, held while ↩ waits to hear
 * what became of the command (SCL-61), else the smart command line while it edits, or the program.
 *
 * @param {Tab|null|undefined} tab
 * @param {boolean} sclOn the Smart command line setting
 * @returns {"copy" | "held" | "commandLine" | "program"}
 */
export function tabTarget(tab, sclOn) {
  if (tab?.copy) return "copy";
  if (tab?.entering) return "held";
  return editsLine(tab, sclOn) ? "commandLine" : "program";
}

/**
 * What the window looks like to a key press.
 *
 * @typedef {object} KeySnapshot
 * @property {boolean} splash the splash screen shows (SPL-04)
 * @property {boolean} dragging a tab is being dragged (USA-02)
 * @property {boolean} dialog a dialog is open
 * @property {"input" | "find" | "failure" | "other"} focus what has the keyboard: the terminal's
 *   input, the find field, the error view of a tab whose shell didn't start, or anything else
 * @property {object[]} keymap the menu's shortcuts, as rebound in Settings (SET-05)
 * @property {{leftOptionKey?: string, rightOptionKey?: string}} options how the Option keys are set
 * @property {{AltLeft: boolean, AltRight: boolean}} optionDown the Option keys held before this key
 * @property {boolean} composing an input method is composing text
 * @property {number} composeKeydowns keys pressed since it began
 * @property {Tab|null} tab the active tab
 * @property {boolean} sclOn the Smart command line setting
 */

/**
 * Where a key press goes, and what happens on the way.
 *
 * @typedef {object} KeyRoute
 * @property {"swallow" | "drag" | "dialog" | "field" | "none" | "menu" | "compose" | "copy" | "held" | "commandLine" | "program"} to
 *   - "swallow": Esc over the splash only closes it; nothing else hears it.
 *   - "drag": Esc puts the tab being dragged back; nothing else hears it.
 *   - "dialog": the open dialog's own.
 *   - "field": the find field's or the error view's own.
 *   - "none": no one's here, such as a ⌘ shortcut, which is the menu's.
 *   - "menu": the menu item `menu`, whose ⌃ or ⌥ shortcut it is.
 *   - "compose": the input method's: its text comes through the input element.
 *   - "copy", "held", "commandLine", "program": the active tab's, as `tabTarget` says.
 * @property {string} [menu] the menu item, for "menu"
 * @property {boolean} [splash] the splash closes first (SPL-04)
 * @property {boolean} [zoom] ⌘+ zooms in, as ⌘= does (TERM-15)
 * @property {boolean} [refocus] the terminal's input takes the keyboard back first, so typing
 *   goes on to the shell wherever focus was
 * @property {boolean} [terminal] the terminal hears the key, so an Option key it is counts as held
 * @property {boolean} [optionAsMeta] Option acts as Meta for this key (TERM-12)
 * @property {"count" | "cancel"} [compose] the key counts toward the composition in progress, or
 *   ends it unsent: a dead key with Option as Meta sends Meta instead
 */

/** Whether a press of ⌘ and `+` (Ctrl and `+` off the Mac): with it held, WebKit may report the
 * unshifted key. */
function zoomsIn(event) {
  const plus = event.key === "+" || (event.code === "Equal" && event.shiftKey);
  const other = event.metaKey ? event.ctrlKey : event.metaKey;
  return commandKey(event) && !other && !event.altKey && plus;
}

/**
 * Where a key press goes (§6 rule 1). In order: over the splash, Esc only closes it (SPL-04); a
 * tab being dragged takes Esc; ⌘+ zooms in; an open dialog keeps every key; the find field and
 * the error view keep theirs, and a menu item's ⌃ or ⌥ shortcut goes to the menu (USA-02). Other
 * ⌘ keys are left to the menu, except ⌘V, which pastes into the terminal. The rest go to the
 * terminal, taking the keyboard back if need be: to an input method composing text, a menu
 * item's shortcut, or the active tab.
 *
 * @param {{key: string, code: string, keyCode?: number, isComposing?: boolean, ctrlKey: boolean, altKey: boolean, shiftKey: boolean, metaKey: boolean}} event
 * @param {KeySnapshot} snapshot
 * @returns {KeyRoute}
 */
export function routeKey(event, snapshot) {
  const route = {};
  if (snapshot.splash) {
    route.splash = true;
    if (splashKey(event) === "swallow") return { ...route, to: "swallow" };
  }
  if (snapshot.dragging && event.key === "Escape") return { ...route, to: "drag" };
  if (zoomsIn(event)) route.zoom = true;
  if (snapshot.dialog) return { ...route, to: "dialog" };
  if (snapshot.focus === "find" || snapshot.focus === "failure") {
    // A key the find field acts on is its own, even if it is a shortcut too.
    const own = snapshot.focus === "find" && fieldKeyAction(event);
    const menu = !own && !event.isComposing && menuKey(event, snapshot.keymap);
    return menu ? { ...route, to: "menu", menu } : { ...route, to: "field" };
  }
  if (snapshot.focus !== "input") {
    if (event.metaKey && event.key.toLowerCase() !== "v") return { ...route, to: "none" };
    route.refocus = true;
  }
  route.terminal = true;
  const down = event.code in snapshot.optionDown ? { ...snapshot.optionDown, [event.code]: true } : snapshot.optionDown;
  route.optionAsMeta = optionIsMeta(down, snapshot.options);
  // Input methods and dead keys compose text. With Option as Meta, a dead key (⌥E, ⌥U, …) has
  // already begun composing an accent when its keydown arrives: that is dropped, and Meta sent.
  if (event.isComposing || event.keyCode === 229) {
    const count = snapshot.composeKeydowns + (snapshot.composing ? 1 : 0);
    const deadKeyAsMeta = route.optionAsMeta && event.altKey && !event.metaKey && count <= 1;
    if (deadKeyAsMeta) route.compose = "cancel";
    else {
      if (snapshot.composing) route.compose = "count";
      const menu = !event.isComposing && menuKey(event, snapshot.keymap);
      return menu ? { ...route, to: "menu", menu } : { ...route, to: "compose" };
    }
  }
  // A menu item's ⌃ or ⌥ shortcut, such as ⌃⇥, is the menu's, not the program's (USA-02).
  const menu = menuKey(event, snapshot.keymap);
  if (menu) return event.isComposing ? { ...route, to: "none" } : { ...route, to: "menu", menu };
  return { ...route, to: tabTarget(snapshot.tab, snapshot.sclOn) };
}

/**
 * What takes a key on the smart command line: the completion menu or history search while open,
 * for the keys they read (SCL-31, SCL-42), with their `action`; else with Vim's keys on, Vim,
 * for Esc and, in Normal mode, keys that read as commands, while typed ones arrive as "text"
 * (VIM-03, VIM-05); else the line's standard keys. The tab's Vim notes the key as it is asked.
 *
 * @param {{key: string, code?: string, ctrlKey: boolean, altKey: boolean, shiftKey: boolean, metaKey: boolean}} key
 * @param {Tab} tab
 * @param {{optionAsMeta?: boolean}} mode
 * @returns {{to: "completion" | "search", action: object} | {to: "vim" | "text" | "line"}}
 */
export function lineTarget(key, tab, { optionAsMeta = false } = {}) {
  const menuAction = tab.completion && menuKeyAction(key);
  if (menuAction) return { to: "completion", action: menuAction };
  const searchAction = tab.search && searchKeyAction(key);
  if (searchAction) return { to: "search", action: searchAction };
  const taker = tab.vim?.takes(key, { optionAsMeta });
  if (taker === "text") return { to: "text" };
  if (taker === "vim") return { to: "vim" };
  return { to: "line" };
}

/**
 * Where text typed into the terminal's input goes: nowhere without a tab; as a paste if it holds
 * a line break, which no key types, so it was put in whole, as by a service, and never runs on
 * its own (SEC-04); else where the tab's keys go.
 *
 * @param {string} text
 * @param {{tab: Tab|null, sclOn: boolean}} snapshot
 * @returns {"none" | "paste" | "copy" | "held" | "commandLine" | "program"}
 */
export function routeText(text, { tab, sclOn }) {
  if (!tab || !text) return "none";
  if (/[\r\n]/.test(text)) return "paste";
  return tabTarget(tab, sclOn);
}

/**
 * Where a paste goes: nowhere without a tab whose shell runs; else where the tab's keys go. In
 * copy mode it goes into the search being typed, and at the prompt into the command line to be
 * looked over, never run (SEC-04).
 *
 * @param {string} text
 * @param {{tab: Tab|null, sclOn: boolean}} snapshot
 * @returns {"none" | "copy" | "held" | "commandLine" | "program"}
 */
export function routePaste(text, { tab, sclOn }) {
  if (!text || !tab || tab.exited || tab.failed) return "none";
  return tabTarget(tab, sclOn);
}

/**
 * What a press of a mouse button on the terminal does (TERM-09, TERM-11, SCL-60):
 * - "none": it isn't the terminal's: an overlay, the new-output button or the error view has it,
 *   or the tab has no session;
 * - "link": with ⌘, opens the link under it (SEC-06);
 * - "copy": in copy mode, moves copy mode's cursor; the program hears nothing;
 * - "report": goes to a program that tracks the mouse, unless ⇧ is down;
 * - "line": on the command line's rows puts its cursor there, else selects;
 * - "extend": with ⇧, extends the selection;
 * - "select": selects characters, words or lines;
 * - "focus": only gives the terminal the keyboard, as other buttons do.
 *
 * @param {{button: number, detail: number, metaKey: boolean, shiftKey: boolean, altKey: boolean}} event
 * @param {{tab: Tab|null, sclOn: boolean, overlay: boolean}} snapshot `overlay`: the press is on
 *   something drawn over the terminal
 */
export function routePress(event, { tab, sclOn, overlay }) {
  if (overlay || !tab?.session) return "none";
  if (commandKey(event)) return event.button === 0 ? "link" : "focus";
  if (tab.copy) return event.button === 0 ? "copy" : "focus";
  const tracking = tracksMouse(tab.view.mode);
  if (tracking && !event.shiftKey) return event.button > 2 ? "focus" : "report";
  if (event.button !== 0) return "focus";
  const plainClick = event.detail === 1 && !event.shiftKey && !event.altKey;
  if (plainClick && tabTarget(tab, sclOn) === "commandLine") return "line";
  if (event.shiftKey && !tracking && event.detail === 1) return "extend";
  return "select";
}

/** `WheelEvent.DOM_DELTA_PIXEL`. */
const DELTA_PIXEL = 0;

/**
 * Where a turn of the wheel or a trackpad scroll goes (TERM-07, TERM-03):
 * - "none": the tab has no session;
 * - "smooth": the scrollback follows the trackpad pixel by pixel, under full motion only (ANI-01);
 * - "report": to a program that tracks the mouse, unless ⇧ is down;
 * - "arrows": as ↑ and ↓ to a full-screen program that asked for that;
 * - "scroll": the scrollback scrolls by whole lines.
 * In copy mode the scrollback scrolls, whatever the program asked for.
 *
 * @param {{deltaMode: number, shiftKey: boolean}} event
 * @param {{tab: Tab|null, motion: string}} snapshot `motion`: the motion level
 */
export function routeWheel(event, { tab, motion }) {
  if (!tab?.session) return "none";
  const mode = tab.view.mode;
  const toProgram = !tab.copy && tracksMouse(mode) && !event.shiftKey;
  const arrows = !tab.copy && mode & MODE.ALT_SCREEN && mode & MOUSE.ALTERNATE_SCROLL;
  // The scrollback itself, rather than a program, scrolls.
  const scrollback = !toProgram && !(mode & MODE.ALT_SCREEN);
  if (scrollback && event.deltaMode === DELTA_PIXEL && motion === "full") return "smooth";
  if (toProgram) return "report";
  if (arrows) return "arrows";
  return "scroll";
}

/**
 * Holds typing or a paste for a shell that isn't ready yet, to send once it is (SPL-04). Typed
 * text joins the text before it; a paste stays separate, because it is sent as a paste.
 *
 * @param {({text: string} | {paste: string})[]} pending
 * @param {{text: string} | {paste: string}} item
 */
export function holdInput(pending, item) {
  const last = pending.at(-1);
  if ("text" in item && last && "text" in last) last.text += item.text;
  else pending.push({ ...item });
}
