// Moving tabs between windows (USA-02): what of a tab goes with it, and where a dragged tab
// lands. The tab's shell runs on; the window it goes to takes up its session where it was.

import { CommandLine } from "./command-line.js";

/** Vim's modes a moved command line keeps; the others are for the moment, and end as Normal. */
const KEPT_VIM_MODES = new Set(["insert", "normal"]);

/**
 * Whether `tab` can move now. A tab whose shell is starting can't, nor one waiting to hear what
 * ↩ did, nor one with a program open at its prompt, as ⌥E opens the editor: the answers are on
 * their way here. A tab whose shell didn't start moves with its error view.
 */
export function canMove(tab) {
  if (!tab || tab.moving) return false;
  if (!tab.session) return Boolean(tab.failed);
  return !tab.entering && !tab.resumed;
}

/**
 * What the page of the window a tab moves to needs to show it as it was, as plain data. What is
 * for the moment, such as menus open on the line and copy mode, is closed before it goes.
 */
export function tabState(tab) {
  return {
    title: tab.title,
    windowTitle: tab.windowTitle,
    private: Boolean(tab.private),
    where: { ...tab.where },
    line: { ...tab.line },
    commandLine: tab.commandLine.toState(),
    commandLineOff: Boolean(tab.commandLineOff),
    vimMode: tab.vim?.mode ?? null,
    pending: tab.pending.map((item) => ({ ...item })),
    ready: Boolean(tab.ready),
    failure: tab.failed ? tab.failure ?? null : null,
    bell: Boolean(tab.bell),
  };
}

/**
 * The fields of a tab taken up from `state`, to lay over a new tab's. `vimMode` is for Vim mode,
 * where the settings have it on.
 */
export function adoptFields(state) {
  return {
    title: state.title,
    windowTitle: state.windowTitle,
    private: state.private,
    where: { ...state.where },
    line: { ...state.line },
    commandLine: CommandLine.fromState(state.commandLine),
    commandLineOff: state.commandLineOff,
    pending: state.pending.map((item) => ({ ...item })),
    ready: state.ready,
    failure: state.failure,
    bell: state.bell,
    vimMode: KEPT_VIM_MODES.has(state.vimMode) ? state.vimMode : state.vimMode ? "normal" : null,
  };
}

/**
 * Where a tab dropped at `x` goes among tabs drawn at `rects` (`{left, width}`, in order): after
 * every tab whose middle it passed. At the end when `x` is null, as tabs merged in are.
 */
export function insertionIndex(x, rects) {
  if (x === null || x === undefined) return rects.length;
  return rects.filter((rect) => x > rect.left + rect.width / 2).length;
}

/** How far a tab must be dragged off the bar, up or down, before it leaves it. */
export const DETACH_DISTANCE = 24;

/**
 * Where a drag in the tab bar stands: still in the bar, moving the tab along it, or off it, to
 * go to another window or a new one. `dy` is how far the pointer is from the bar, up or down.
 */
export function dragZone(dy) {
  return Math.abs(dy) > DETACH_DISTANCE ? "out" : "bar";
}
