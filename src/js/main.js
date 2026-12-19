// App and UI for one window: tabs, titles, overlays and dialogs, and carrying out where input goes.
//
// Every input event has one destination (SRS §6 rule 1), which input.js decides: one listener here
// for each kind of event takes a snapshot of the window, asks input.js, and carries out its answer.
// Keys go to an open dialog or the find bar when it has focus, else to the active tab: to its
// smart command line while the shell waits at its prompt, with Vim's keys when they are on, else
// to its program, held until the shell is ready. Over the splash screen, a key or click first
// closes it. The mouse opens links with ⌘, goes to a program that tracks the mouse, or selects
// text. Each part of the window that follows a setting watches it in the settings store
// (settings-store.js), beside its own code.
//
// Interface: none. This is the window's entry script, which nothing imports.

import { mayExpand } from "./abbreviations.js";
import { createActionRouter } from "./actions.js";
import { applyAppearance } from "./appearance.js";
import { CommandLine, indexAtCell, keyAction, nextBoundary } from "./command-line.js";
import { CompletionMenu, CompletionMenuView, layoutMenu } from "./completion-menu.js";
import { CopyKeys } from "./copy-mode.js";
import { HistorySearch, HistorySearchView, HistoryWalk, layoutSearch } from "./history.js";
import {
  chooseShellDialog,
  confirmDialog,
  openDialog,
  openShortcutsSheet,
  pasteQuestion,
  runningMessage,
} from "./dialogs.js";
import { linkLabel, linkText } from "./link-label.js";
import { FindBar } from "./find-bar.js";
import { Guard, reporter } from "./guard.js";
import {
  BUNDLED_FONT,
  clampFontSize,
  featureSettings,
  fontStack,
  ligaturesKeepGrid,
  loadFont,
  needsSyntheticBold,
  zoomedFontSize,
} from "./fonts.js";
import { Indicators } from "./indicators.js";
import { InfoPanelView, layoutPanel, listingPanel, notePanel } from "./info-panel.js";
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
} from "./input.js";
import {
  Channel,
  MAC,
  closeWindow,
  destroyWindow,
  invoke,
  listenAll,
  listenHere,
  onCloseRequested,
  setWindowTitle,
} from "./ipc.js";
import { encodeKey } from "./keys.js";
import { changeAppearance, motionLevel, watchVisibility, whenFinished } from "./motion.js";
import { BUTTON, cellAt, encodeMouse, selectionKind, wantsReport } from "./mouse.js";
import { SettingsNotice } from "./notice.js";
import { OverlayHost } from "./overlays.js";
import { perf, startRecording } from "./perf.js";
import { ScrollTracker } from "./scroll.js";
import { Announcer, Reader, ScreenText, afterPaint, copyAnnouncement } from "./screen-reader.js";
import { createSettingsStore } from "./settings-store.js";
import { commandKey } from "./shortcuts.js";
import { Splash } from "./splash.js";
import { adoptFields, canMove, insertionIndex, tabState } from "./tab-move.js";
import { TabBar, TabModel, tabBarVisible } from "./tabs.js";
import {
  MODE,
  TerminalView,
  exitMessage,
  failureReason,
  failureTitle,
  fitGrid,
  measureCell,
  rowText,
} from "./terminal-view.js";
import { Vim } from "./vim.js";

const scriptStart = performance.now();
const init = await invoke("window_init");
// Measurements, only when the app records them (TWOMINAL_PERF).
if (init.perf) {
  startRecording((entries) => invoke("perf_record", { entries }).catch(() => {}));
  perf.mark("script", scriptStart);
  perf.mark("init");
}
// The settings, the appearance, the menu's shortcuts and the keyboard layout (Settings and Theme,
// §6). Each part of the window that follows one of them watches it, beside its own code.
const store = createSettingsStore(init);
applyAppearance(document.documentElement, store.appearance);
// A new look cross-fades the window (THM-04).
store.watch(
  (state) => state.appearance,
  (appearance) => changeAppearance(document.documentElement, appearance, document),
);

/** Writes each shortcut the page names, `data-shortcut`, as the keymap has it now: in a `kbd`,
 * or at the end of a button's title. */
function showShortcuts(keymap) {
  for (const element of document.querySelectorAll("[data-shortcut]")) {
    const keys = keymap.find((binding) => binding.id === element.dataset.shortcut)?.display ?? "";
    if (element.tagName === "KBD") element.textContent = keys;
    else element.title = element.title.replace(/ \(.*\)$/, "") + (keys ? ` (${keys})` : "");
  }
}
showShortcuts(store.keymap);
store.watch((state) => state.keymap, showShortcuts);
// Animations and the cursor blink pause while the window can't be seen (ANI-06).
watchVisibility(document);

// The splash screen (SPL), in the window in front at a cold start only (SPL-08). A reloaded
// page still has the layer from the init script, so it goes at once.
const splashElement = document.getElementById("splash");
let splash = null;
/** The tab whose shell the splash waits for (SPL-03): the active one at the start. */
let splashTab = null;
if (init.splash) {
  splashElement.querySelector(".splash-version").textContent = `Version ${init.version}`;
  splash = new Splash(splashElement);
  splash.closed.then(() => perf.mark("splash-closed"));
} else {
  splashElement.remove();
  delete document.documentElement.dataset.splash;
}

// Every key is heard here first, on the window as it is captured, before anything else in the page
// hears it, and goes where input.js says (§6 rule 1). Over the splash a key first closes it, from
// the page's first moments; Esc does nothing else, other keys go on to the shell (SPL-04).
let started = false;
addEventListener("keydown", (event) => onKey(event), { capture: true });

splashElement.addEventListener("mousedown", (event) => {
  // The input keeps focus, so typing goes on to the shell.
  event.preventDefault();
  splash?.dismiss();
});

const area = document.getElementById("terminal-area");
const views = document.getElementById("views");
const input = document.getElementById("input");
const newOutputButton = document.getElementById("new-output");
// Says what screen readers should hear without moving focus (USA-05).
const announcer = new Announcer(document.getElementById("announcer"));
const linkTarget = document.getElementById("link-target");
const shortcutsDialog = document.getElementById("shortcuts");
const tourDialog = document.getElementById("tour");
const confirmElement = document.getElementById("confirm");
const chooseShellElement = document.getElementById("choose-shell");

// The font (FNT-01): the Font setting, with this window's zoom on top (TERM-15). Cells are
// measured in the font itself, once it has loaded.
let zoomOffset = 0;
/** Whether the font's ligatures keep the grid (FNT-06); they are turned off where they don't. */
let ligaturesSafe = true;
setFontStyles();
await loadFont(document.fonts, fontStack(store.settings.font.family), fontSize());
checkLigatures();
let cell = measureCell(views);
let grid = fitGrid(views, cell);
perf.mark("font");
let windowFocused = document.hasFocus();

const tabs = new TabModel();
const tabBar = new TabBar(document.getElementById("tabbar"), tabs, {
  onSelect: (id) => activate(id),
  onClose: (id) => requestCloseTab(id),
  onNew: () => runAction("new-tab"),
  onMove: (id, index) => moveTab(id, index),
  // Dragged off the bar (USA-02): onto another window's tab bar, or anywhere else for a new
  // window there. A lone tab dropped anywhere but another window stays.
  onDragOver: (point) => invoke("tab_drag_over", point),
  onDragOut: (id, { over, drop, grab }) => {
    const tab = tabs.get(id);
    if (over) return moveTabs([tab], { kind: "window", label: over.label, x: over.x });
    if (tabs.count < 2) return false;
    return moveTabs([tab], { kind: "newWindow", drop, grab });
  },
  onDragEnd: () => invoke("tab_drag_end").catch(() => {}),
});
const overlays = new OverlayHost(document.getElementById("overlay-layer"), {
  metrics: () => {
    const [editTop, editBottom] = tabs.active?.view.editRows() ?? [grid.rows - 1, grid.rows - 1];
    return { rows: grid.rows, editTop, editBottom };
  },
  setShift: (rows) => tabs.active?.view.setShift(rows),
});
const indicators = new Indicators(overlays);
const findBar = new FindBar({
  search: (query, caseSensitive) => withSession((id) => invoke("session_find", { id, query, caseSensitive })),
  step: (up) => withSession((id) => invoke("session_find_step", { id, up })),
  show: (element) => overlays.show("find", element, { anchor: "top", height: 2 }),
  hide: () => overlays.hide("find"),
  closed: () => {
    withSession((id) => invoke("session_find_close", { id }));
    input.focus();
  },
});

const completionView = new CompletionMenuView(document, {
  pick: (index) => {
    const tab = tabs.active;
    if (!tab?.completion) return;
    tab.completion.selected = index;
    acceptCompletion(tab);
  },
});

const historyView = new HistorySearchView(document, {
  pick: (index) => {
    const tab = tabs.active;
    if (!tab?.search) return;
    tab.search.selected = index;
    acceptSearch(tab);
  },
});

const infoView = new InfoPanelView(document, {
  close: () => {
    if (tabs.active) closeInfo(tabs.active);
  },
});

let resolveFirstFrame;
const firstFrame = new Promise((resolve) => (resolveFirstFrame = resolve));

/** Calls the active tab's session, if it has one; failures resolve to null. */
function withSession(call) {
  const id = tabs.active?.session;
  if (!id) return Promise.resolve(null);
  return call(id).catch((error) => {
    console.warn(error);
    return null;
  });
}

// Tabs and sessions

/** Opens a tab in `cwd`, or where session `cwdFrom` is; nothing typed in a `private` one is kept. */
function openTab(where = {}) {
  const previous = tabs.active;
  const tab = tabs.add(tabFields(where));
  syncVim(tab);
  showActive(previous);
  startSession(tab);
  return tab;
}

/** What a new tab starts with, its view included, before its shell starts. */
function tabFields({ cwd = null, cwdFrom = null, private: isPrivate = false } = {}) {
  const view = new TerminalView(views, {
    smoothCursor: () => store.settings.smoothCursor,
    splitLigatures: () => ligaturesOn() && store.settings.font.splitLigaturesAtCursor,
    cell: () => cell,
  });
  // Its screen as text for screen readers, and its new output said (USA-05).
  const reader = new Reader({
    view,
    screenText: new ScreenText(document, view.grid),
    say: (text) => announcer.say(text),
    context: () => (tabs.active?.reader === reader ? readingKey(tabs.active) : null),
  });
  return {
    title: "Twominal",
    windowTitle: "Twominal",
    session: null,
    view,
    reader,
    // Reported by copy mode, Vim mode, private mode and the smart command line (UI-05).
    indicators: { copy: null, vimMode: null, private: isPrivate, scl: null },
    // Nothing typed here is stored, by Twominal or by the shell, nor reopened (SCL-45).
    private: isPrivate,
    // Where the shell stands for the smart command line, as its session last said (SCL-02).
    line: { state: "starting", seq: 0 },
    // The command being edited at the prompt, and whether the user turned it off here (SCL-06).
    commandLine: new CommandLine(),
    commandLineOff: false,
    // Vim's keys for the command line, while the setting has them on (VIM-01).
    vim: null,
    // Copy mode while it is on (VIM-10): `{seq, keys, status, confirmed, link}`.
    copy: null,
    // Numbers the requests for suggestions, so only the latest one's answer shows (SCL-12).
    suggestions: 0,
    // Numbers the requests for highlighting, and the one whose answer shows (SCL-20).
    highlights: 0,
    highlightShown: 0,
    // The completion menu while it is open, and the requests for completions, numbered so only
    // the latest one's answer counts (SCL-30 – SCL-32).
    completion: null,
    completions: 0,
    // A walk through the history with ↑ and ↓ (SCL-41), and history search while it is open,
    // with its requests numbered like the completions' (SCL-42).
    walk: null,
    search: null,
    searches: 0,
    // A note or listing under the line (SCL-64, SCL-65), and the requests for one, numbered so
    // an answer shows only while nothing has happened since.
    info: null,
    infos: 0,
    // ↩ waiting to hear whether the command ran or goes on to a new line (SCL-61), with the
    // input that came meanwhile, held to act on after.
    entering: null,
    // Counts what went to the shell, so a step of the smart command line that fails after
    // sending something isn't sent again (REL-04).
    sends: 0,
    // What to do once a program run at the prompt, such as the editor, gives the line back.
    resumed: null,
    // Where the shell starts, kept for Retry.
    where: { cwd, cwdFrom },
    // The shell waits for input; until then, typing is held in `pending` (SPL-04).
    ready: false,
    pending: [],
    // The shell didn't start, and the error view shows (SPL-09), with why: `{cause, detail}`.
    failed: false,
    failure: null,
    // Counts starts, so events from an abandoned start are ignored.
    attempt: 0,
    // On its way to another window (USA-02).
    moving: false,
  };
}

/**
 * How long starting a shell may take before the tab says so, with Retry: a session that never
 * answers must not leave its tab starting for ever (REL-02).
 */
const SPAWN_TIMEOUT_MS = 10_000;

/** Starts a shell for `tab`. Its events count only while this is the tab's latest start. */
async function startSession(tab) {
  const attempt = ++tab.attempt;
  const current = () => tabs.get(tab.id) === tab && tab.attempt === attempt;
  tab.ready = false;
  tab.failed = false;
  tab.exited = false;
  tab.line = { state: "starting", seq: 0 };
  tab.commandLine.clear();
  showCommandLine(tab);
  tab.view.showStarting();

  const channel = new Channel();
  channel.onmessage = (event) => {
    if (current() && !tab.failed) onSessionEvent(tab, event);
  };
  const asked = grid;
  const spawning = invoke("session_spawn", {
    onEvent: channel,
    cols: grid.cols,
    rows: grid.rows,
    cellWidth: cell.width,
    cellHeight: cell.height,
    cwd: tab.where.cwd,
    cwdFrom: tab.where.cwdFrom,
    private: tab.private,
  });
  let timer;
  const late = new Promise((_, reject) => {
    timer = setTimeout(() => reject("Twominal took too long to start the shell."), SPAWN_TIMEOUT_MS);
  });
  let id;
  try {
    id = await Promise.race([spawning, late]);
  } catch (error) {
    // A session that starts after all, too late, is closed.
    spawning.then((id) => invoke("session_close", { id }), () => {});
    if (current()) fail(tab, { error });
    return;
  } finally {
    clearTimeout(timer);
  }
  // Closed meanwhile, or its shell already ended (`exited` can come before this reply).
  if (!current() || tab.failed) {
    invoke("session_close", { id });
    return;
  }
  tab.session = id;
  perf.mark("spawned", undefined, { tab: tab.id });
  // A session starts out drawing; one that shouldn't stops now.
  tab.drawing = true;
  syncDrawing(tab);
  if (tab.frameOwed) acknowledgeFrame(tab);
  if (tabs.activeId === tab.id) reportFocus(tab, windowFocused);
  if (grid !== asked) resizeSession(tab);
  sendPending(tab);
  reportTabs();
}

/** Sends what was typed or pasted while the shell started, once it waits for input (SPL-04). */
function sendPending(tab) {
  if (!tab.ready || !tab.session) return;
  const items = tab.pending.splice(0);
  for (const item of items) {
    if ("paste" in item) invoke("session_paste", { id: tab.session, text: item.paste });
    else invoke("session_input", { id: tab.session, data: item.text });
  }
  // The shell's own line editor has it, so it edits this line.
  if (items.length && tab.line.state === "prompt") {
    tab.line = { ...tab.line, state: "native" };
    lineChanged(tab);
  }
}

/**
 * Shows why the shell didn't start, with Retry and Choose Another Shell (SPL-09). `cause` is
 * the error from starting it, or the status it exited with before it was ready. What the user
 * typed meanwhile is kept for the next start; what they type at the error view is not.
 *
 * Or, for `{failed: true}`, that the session stopped on a problem of Twominal's own, with
 * Restart and Show Report: other tabs go on (REL-02), and a report was kept (REL-05).
 */
function fail(tab, cause) {
  const detail = "code" in cause ? tab.view.lastLines(5).join("\n") : "";
  if (tab.session) invoke("session_close", { id: tab.session });
  tab.session = null;
  tab.failed = true;
  // As plain data, so it can go with the tab to another window (USA-02).
  tab.failure = { cause: "error" in cause ? { error: String(cause.error) } : { ...cause }, detail };
  closeCompletion(tab);
  closeSearch(tab);
  closeInfo(tab);
  showCommandLine(tab);
  showFailure(tab);
  if (tab === splashTab) splash.ready();
  reportTabs();
  // Focused once the splash is gone, so keys typed over it don't press Retry.
  Promise.resolve(splash?.closed).then(() => {
    if (tab === tabs.active && tab.failed && !document.querySelector("dialog[open]")) focusTerminal();
  });
}

/** Shows `tab`'s error view, for the failure it records, with what can be done about it. */
function showFailure(tab) {
  const { cause, detail } = tab.failure;
  const actions = cause.failed
    ? [
        { label: "Restart", run: () => retry(tab) },
        { label: "Show Report", run: () => invoke("report_reveal").catch((error) => console.warn(error)) },
      ]
    : [
        { label: "Retry", run: () => retry(tab) },
        { label: "Choose Another Shell…", run: () => chooseShell(tab) },
        // The Shell section, where a custom shell can be set or cleared (SPL-09).
        { label: "Open Settings", run: () => invoke("settings_open", { section: "shell" }).catch((error) => console.warn(error)) },
      ];
  tab.view.showFailure({ title: failureTitle(cause), reason: failureReason(cause), detail, actions });
}

function retry(tab) {
  if (!tabs.get(tab.id) || !tab.failed) return;
  tab.view.clearFailure();
  startSession(tab);
  if (tab === tabs.active) focusTerminal();
}

/** Lets the user pick a shell from those installed, then starts it (SPL-09). */
async function chooseShell(tab) {
  const choices = await invoke("shells_list").catch(() => null);
  if (!choices) return;
  const shell = await chooseShellDialog(chooseShellElement, choices);
  if (shell === undefined) return;
  try {
    await invoke("settings_set_shell", { shell });
  } catch (error) {
    console.warn(error);
    return;
  }
  retry(tab);
}

/**
 * What saying `tab`'s new output depends on, or null while it isn't said (USA-05): with the
 * setting off, in a window in the background, while a full-screen program runs, while the view is
 * scrolled back, or in copy mode, which says where its cursor goes instead.
 */
function readingKey(tab) {
  const view = tab.view;
  if (!store.settings.announceOutput || !windowFocused || document.hidden) return null;
  if (tab.copy || tab.failed || view.offset > 0 || view.mode & MODE.ALT_SCREEN) return null;
  return `${view.rowRuns.length}x${view.cols}`;
}

function showFrame(tab, event) {
  perf.frame(document.hidden);
  tab.view.applyFrame(event, copyFrame(tab, event));
  tab.reader.changed();
  if (tab === tabs.active) {
    // In the same task as the frame, so a scrolled line hands over without a jump.
    followScroll(tab, event);
    overlays.layout();
    placeInput();
    showNewOutput();
    if (findBar.isOpen && event.find) findBar.setStatus(event.find);
    showCopyLink(tab);
    perf.drawn();
  }
}

function onSessionEvent(tab, event) {
  switch (event.type) {
    case "frame":
      // The line is drawn with the frame. Whatever fails, the session hears the frame is in, so
      // it isn't left waiting for the page (REL-04).
      try {
        guardLine(tab, () => showFrame(tab, event));
      } finally {
        resolveFirstFrame();
        acknowledgeFrame(tab);
      }
      break;
    case "title":
      tab.title = event.tab;
      tab.windowTitle = event.window;
      tabBar.render();
      if (tab === tabs.active) setWindowTitle(event.window);
      break;
    case "bell":
      ring(tab);
      break;
    case "ready":
      perf.mark("ready", undefined, { tab: tab.id });
      tab.ready = true;
      tab.view.hideStarting();
      sendPending(tab);
      lineChanged(tab);
      if (tab === splashTab) splash.ready();
      break;
    case "commandLine": {
      // A new prompt starts with an empty line.
      if (event.state === "prompt" && event.seq !== tab.line.seq) {
        closeCompletion(tab);
        closeSearch(tab);
        closeInfo(tab);
        tab.walk = null;
        tab.resumed = null;
        tab.commandLine.clear();
        tab.vim?.reset(tab.commandLine, store.settings.vimStartMode);
      }
      tab.line = { state: event.state, seq: event.seq };
      lineChanged(tab);
      // The same line, back from a program run beside it (SCL-63).
      const resumed = tab.resumed;
      if (resumed?.seq === tab.line.seq && editsCommandLine(tab)) {
        tab.resumed = null;
        resumed.then();
      }
      break;
    }
    case "confirmPaste":
      confirmPaste(tab, event.text, event.lines);
      break;
    case "failed":
      fail(tab, { failed: true });
      break;
    case "exited":
      if (!tab.ready) {
        fail(tab, { code: event.code });
      } else if (store.settings.whenShellExits === "keep") {
        tab.exited = true;
        showCommandLine(tab);
        tab.view.showExit(exitMessage(event.code));
        tabBar.render();
      } else {
        closeTab(tab.id);
      }
      break;
  }
}

// Each session sends its next frame once the page has taken in the last, so frames never queue
// up here ahead of typing (PERF-05, PERF-06). Said as soon as the frame is in the page, not once
// it is painted: waiting for the paint held each echo of a key back a display refresh (PERF-03).
function acknowledgeFrame(tab) {
  tab.frameOwed = !tab.session;
  if (tab.session && !tab.exited) invoke("session_frame_shown", { id: tab.session }).catch(() => {});
}

// Only the active tab's session draws, and only while the window can be seen: hidden windows,
// minimized or fully covered, do no rendering work (PERF-08, ANI-06). A session shown again
// draws all of its view at once.
function syncDrawing(tab) {
  if (!tab?.session) return;
  const drawing = tab === tabs.active && !document.hidden;
  if (tab.drawing === drawing) return;
  tab.drawing = drawing;
  invoke("session_set_visible", { id: tab.session, visible: drawing });
}

document.addEventListener("visibilitychange", () => {
  for (const tab of tabs.tabs) syncDrawing(tab);
});

/** Brings the window in line with the active tab after it changed from `previous`. */
function showActive(previous = null) {
  const tab = tabs.active;
  if (previous && previous !== tab) {
    closeCompletion(previous);
    closeSearch(previous);
    closeInfo(previous);
    previous.view.hide();
    previous.view.setLink(null);
    if (previous.session) {
      syncDrawing(previous);
      if (windowFocused) reportFocus(previous, false);
      if (findBar.isOpen) invoke("session_find_close", { id: previous.session });
    }
  }
  resetScroll();
  if (tab) {
    tab.view.show();
    tab.bell = false;
    tab.reader.reset();
    tab.reader.changed();
    if (tab.session && previous !== tab) {
      syncDrawing(tab);
      if (windowFocused) reportFocus(tab, true);
      if (findBar.isOpen) findBar.search();
    }
    setWindowTitle(tab.windowTitle);
    tab.indicators.scl = commandLineIndicator(tab);
    indicators.render(tab.indicators);
    overlays.layout();
    placeInput();
    syncMenu();
  }
  clearLink();
  showNewOutput();
  tabBar.setVisible(tabBarVisible(tabs.count, store.settings.alwaysShowTabBar));
  tabBar.render();
  reportTabs();
  focusTerminal();
}

// The tab bar shows with more than one tab, or always by its setting.
store.watch(
  (state) => state.settings.alwaysShowTabBar,
  (always) => tabBar.setVisible(tabBarVisible(tabs.count, always)),
);

/** Gives the keyboard to the active tab: its error view, else the terminal input. */
function focusTerminal() {
  if (findBar.hasFocus()) return;
  if (tabs.active?.failed && tabs.active.view.focusFailure()) return;
  input.focus();
}

function activate(id) {
  const previous = tabs.active;
  if (tabs.activate(id)) showActive(previous);
}

function cycleTab(delta) {
  const previous = tabs.active;
  if (tabs.cycle(delta)) showActive(previous);
}

/** Scrolls the active tab's view, as View ▸ Scroll asks; copy mode moves its own view. */
function scrollView({ delta = 0, to = null }) {
  const tab = tabs.active;
  if (!tab?.session || tab.copy) return;
  resetScroll();
  invoke("session_scroll", { id: tab.session, delta, to }).catch((error) => console.warn(error));
}

function moveTab(id, index) {
  if (!tabs.move(id, index)) return;
  tabBar.render({ flip: true });
  reportTabs();
}

/** Closes a tab, first asking if a program other than the idle shell runs in it (TERM-13). */
async function requestCloseTab(id) {
  const tab = tabs.get(id);
  if (!tab) return;
  const program = await busyProgram(tab);
  if (program) {
    const confirmed = await confirmDialog(confirmElement, {
      title: "Close this tab?",
      message: runningMessage([program], "tab"),
      confirm: "Close",
    });
    if (!confirmed) return;
  }
  closeTab(id);
}

// Moving tabs between windows (USA-02): Window ▸ Move Tab to New Window and Merge All Windows,
// and dragging a tab out of the bar. The tab's shell runs on: its session waits while the tab is
// on its way, then the window it goes to takes it up, with what this page knew of it.

/**
 * Moves `list`'s tabs to `to`: `{kind: "window", label, x}` or `{kind: "newWindow", drop, grab}`.
 * Those that can't move now stay. Resolves to whether any went.
 */
async function moveTabs(list, to) {
  const moving = list.filter(canMove);
  if (moving.length === 0) return false;
  for (const tab of moving) {
    prepareMove(tab);
    tab.moving = true;
  }
  const payload = moving.map((tab) => ({ session: tab.session ?? null, state: tabState(tab) }));
  try {
    await invoke("tab_move", { tabs: payload, to });
  } catch (error) {
    console.warn(error);
    for (const tab of moving) tab.moving = false;
    return false;
  }
  for (const tab of moving) detachTab(tab.id);
  if (tabs.count > 0) reportTabs();
  return true;
}

/** Closes what is open over a tab, and leaves copy mode, before it goes. */
function prepareMove(tab) {
  leaveCopyMode(tab);
  if (tab === tabs.active && tab.session) {
    if (findBar.isOpen) invoke("session_find_close", { id: tab.session }).catch(() => {});
    if (windowFocused) reportFocus(tab, false);
  }
  closeCompletion(tab);
  closeSearch(tab);
  closeInfo(tab);
  tab.walk = null;
}

/** Takes a tab that has gone to another window out of this one; its session goes on there. */
function detachTab(id) {
  const wasActive = tabs.activeId === id;
  const previous = tabs.active;
  const tab = tabs.close(id);
  if (!tab) return;
  // What its session still sends here no longer counts.
  tab.attempt++;
  tab.reader.stop();
  tab.view.destroy();
  if (tabs.count === 0) {
    // The last tab left: the window goes, with nothing to ask (TERM-13).
    destroyWindow();
    return;
  }
  showActive(wasActive ? null : previous);
}

/**
 * Takes up tabs moved here, `moved` as `{session, state}`, at `x` in the tab bar or at its end.
 * With `activate`, the last of them becomes the active tab. Each attaches to its session once
 * the window is laid out for it, so the session is sized once.
 */
function adoptTabs(moved, { x = null, activate: activateMoved = false } = {}) {
  const previous = tabs.active;
  let index = insertionIndex(x, tabBar.rects());
  const adopted = [];
  for (const { session, state } of moved) {
    const fields = adoptFields(state);
    const { vimMode, ...rest } = fields;
    const tab = tabs.insert({ ...tabFields({ ...fields.where, private: fields.private }), ...rest }, index++);
    tab.indicators.private = tab.private;
    syncVim(tab);
    if (tab.vim && vimMode) tab.vim.reset(tab.commandLine, vimMode);
    if (tab.failure) {
      tab.failed = true;
      showFailure(tab);
    } else if (!tab.ready) {
      tab.view.showStarting();
    }
    adopted.push({ tab, session });
  }
  if (activateMoved && adopted.length) tabs.activate(adopted.at(-1).tab.id);
  for (const { tab } of adopted) if (tab !== tabs.active) tab.view.hide();
  showActive(previous);
  refit();
  for (const { tab, session } of adopted) {
    lineChanged(tab);
    if (session) attachSession(tab, session);
  }
  reportTabs();
}

/** Has `tab` take up `session`, moved here with it; its events count from now on. */
async function attachSession(tab, session) {
  const attempt = ++tab.attempt;
  const current = () => tabs.get(tab.id) === tab && tab.attempt === attempt;
  const channel = new Channel();
  channel.onmessage = (event) => {
    if (current() && !tab.failed) onSessionEvent(tab, event);
  };
  const asked = grid;
  tab.drawing = tab === tabs.active && !document.hidden;
  try {
    await invoke("session_attach", {
      onEvent: channel,
      id: session,
      cols: grid.cols,
      rows: grid.rows,
      cellWidth: cell.width,
      cellHeight: cell.height,
      visible: tab.drawing,
    });
  } catch (error) {
    console.warn(error);
    invoke("session_close", { id: session }).catch(() => {});
    if (current()) fail(tab, { failed: true });
    return;
  }
  if (!current()) {
    invoke("session_close", { id: session }).catch(() => {});
    return;
  }
  tab.session = session;
  syncDrawing(tab);
  if (tab.frameOwed) acknowledgeFrame(tab);
  if (tabs.activeId === tab.id) reportFocus(tab, windowFocused);
  if (grid !== asked) resizeSession(tab);
  sendPending(tab);
  reportTabs();
}

// Another window's tab, dragged over this one's tab bar, and where it would go.
listenHere("tab-drag-over", (event) => tabBar.showDrop(event.payload.x));
listenHere("tab-drag-leave", () => tabBar.hideDrop());

listenHere("tabs-adopt", (event) => {
  const { tabs: moved, x } = event.payload;
  adoptTabs(moved, { x, activate: x !== null });
});
// Window ▸ Merge All Windows: every tab that can goes to the window named.
listenHere("merge-into", (event) => moveTabs([...tabs.tabs], { kind: "window", label: event.payload, x: null }));

function closeTab(id) {
  const wasActive = tabs.activeId === id;
  const previous = tabs.active;
  const closing = tabs.get(id);
  if (closing) {
    closeCompletion(closing);
    closeSearch(closing);
  }
  const tab = tabs.close(id);
  if (!tab) return;
  tab.reader.stop();
  tab.view.destroy();
  if (tab.session) invoke("session_close", { id: tab.session });
  if (tabs.count === 0) {
    // Already confirmed, or nothing ran: close without asking again.
    destroyWindow();
    return;
  }
  showActive(wasActive ? null : previous);
}

function busyProgram(tab) {
  if (!tab.session || tab.exited) return Promise.resolve(null);
  return invoke("session_busy_program", { id: tab.session }).catch(() => null);
}

// Closing the window by any means asks first while programs run (TERM-13).
onCloseRequested(async (event) => {
  const programs = (await Promise.all(tabs.tabs.map(busyProgram))).filter(Boolean);
  if (programs.length === 0) return;
  const confirmed = await confirmDialog(confirmElement, {
    title: "Close this window?",
    message: runningMessage(programs, "window"),
    confirm: "Close",
  });
  if (!confirmed) event.preventDefault();
});

listenHere("confirm-quit", async (event) => {
  const confirmed = await confirmDialog(confirmElement, {
    title: "Quit Twominal?",
    message: runningMessage(event.payload, "quit"),
    confirm: "Quit",
  });
  if (confirmed) invoke("app_quit");
});

/**
 * Tells the backend this window's tabs, so they reopen after a relaunch (TERM-18). Private tabs
 * leave no trace, not even their directory (SCL-45).
 */
function reportTabs() {
  const live = tabs.tabs.filter((tab) => tab.session && !tab.private);
  invoke("window_tabs_changed", {
    sessions: live.map((tab) => tab.session),
    active: Math.max(0, live.indexOf(tabs.active)),
  });
}

function resizeSession(tab) {
  if (!tab.session) return;
  // A resize reflows the text, and copy mode drops the selection being made.
  if (tab.copy) tab.copy.keys.visual = null;
  invoke("session_resize", {
    id: tab.session,
    cols: grid.cols,
    rows: grid.rows,
    cellWidth: cell.width,
    cellHeight: cell.height,
  });
}

/** Fits the grid to the window and tells every session its new size (TERM-08). */
function refit() {
  const next = fitGrid(views, cell);
  if (next.cols === grid.cols && next.rows === grid.rows) return;
  grid = next;
  resetScroll();
  tabs.tabs.forEach(resizeSession);
  if (tabs.active?.completion) showCompletion(tabs.active);
  if (tabs.active?.search) showSearch(tabs.active);
  if (tabs.active?.info) renderInfo(tabs.active);
  overlays.layout();
  placeInput();
}

// Reported once per frame while the window is being resized, so programs redraw as it changes.
let resizeFrame = 0;
new ResizeObserver(() => {
  resizeFrame ||= requestAnimationFrame(() => {
    resizeFrame = 0;
    refit();
  });
}).observe(views);

/** Zooms this window's text (TERM-15), from the Font setting's size. */
function zoom(action) {
  const size = zoomedFontSize(fontSize(), action, store.settings.font.size);
  if (size === fontSize()) return;
  zoomOffset = size - store.settings.font.size;
  applyFont();
}

/** This window's font size: the Font setting's, zoomed. */
function fontSize() {
  return clampFontSize(store.settings.font.size + zoomOffset);
}

/** Whether ligatures are drawn: the setting is on and the font keeps them on the grid. */
function ligaturesOn() {
  return store.settings.font.ligatures && ligaturesSafe;
}

/** Sets the font's custom properties and attributes, which the terminal's styles follow. */
function setFontStyles() {
  const root = document.documentElement;
  const { family, lineHeight, features } = store.settings.font;
  root.style.setProperty("--term-font", fontStack(family));
  root.style.setProperty("--term-font-size", `${fontSize()}px`);
  root.style.setProperty("--term-line-height", String(lineHeight));
  root.style.setProperty("--term-font-features", featureSettings(features));
  root.dataset.ligatures = store.settings.font.ligatures ? "on" : "off";
}

/** Turns ligatures off for a font whose ligatures would move the grid (FNT-06). */
function checkLigatures() {
  ligaturesSafe = !store.settings.font.ligatures || ligaturesKeepGrid(views);
  document.documentElement.dataset.ligatures = ligaturesOn() ? "on" : "off";
}

// A new Font setting shows at once, this window's zoom kept on top (FNT-12).
store.watch(
  (state) => state.settings.font,
  () => applyFont(),
);

let fontSequence = 0;
/** The installed monospaced families, fetched once, and again for a family not among them. */
let installedFonts = null;

async function installedFamilies(family) {
  const fetch = () => (installedFonts = invoke("fonts_monospaced").catch(() => []));
  const families = await (installedFonts ?? fetch());
  return families.some((candidate) => candidate.name === family) ? families : fetch();
}

/**
 * Applies the Font setting and this window's zoom to every tab, live (FNT-12): the font loads,
 * cells are measured in it, every session gets its new size and every view redraws.
 */
async function applyFont() {
  const sequence = ++fontSequence;
  setFontStyles();
  await loadFont(document.fonts, fontStack(store.settings.font.family), fontSize());
  if (sequence !== fontSequence) return;
  checkLigatures();
  cell = measureCell(views);
  // The cells changed size even if their number did not.
  grid = { cols: 0, rows: 0 };
  refit();
  for (const tab of tabs.tabs) tab.view.redraw();
  checkBoldFace(sequence);
}

/**
 * Draws bold in a way that keeps the grid when the family has no bold face of its own (FNT-11):
 * WebKit's synthesized bold is wider than the cell.
 */
async function checkBoldFace(sequence = fontSequence) {
  const family = store.settings.font.family;
  const synthetic =
    family !== BUNDLED_FONT && needsSyntheticBold(family, await installedFamilies(family));
  if (sequence !== fontSequence) return;
  if (synthetic) document.documentElement.dataset.bold = "synthetic";
  else delete document.documentElement.dataset.bold;
}

// Scrollback (TERM-07): a view scrolled back stays put while output arrives, and says so.

function showNewOutput() {
  const tab = tabs.active;
  const shown = Boolean(tab?.view.newOutput);
  newOutputButton.hidden = !shown;
  if (!tab) return;
  // Said once as it comes, while the view is scrolled back (USA-05).
  if (shown && !tab.toldNewOutput && store.settings.announceOutput && windowFocused) {
    afterPaint(() => announcer.say("New output."));
  }
  tab.toldNewOutput = shown;
}

newOutputButton.addEventListener("click", () => {
  resetScroll();
  withSession((id) => invoke("session_scroll", { id, delta: 0, toBottom: true }));
  input.focus();
});

// The bell (TERM-16): a brief flash, a mark on a background tab, and optionally a sound.

function ring(tab) {
  const now = performance.now();
  if (now - (tab.lastBell ?? -Infinity) < 100) return;
  tab.lastBell = now;
  if (store.settings.bellSound) invoke("bell_sound");
  if (!store.settings.visualBell) return;
  if (tab === tabs.active) {
    area.classList.remove("bell");
    void area.offsetWidth;
    area.classList.add("bell");
  } else {
    tab.bell = true;
    tabBar.render();
  }
}

area.addEventListener("animationend", (event) => {
  if (event.animationName === "bell-flash") area.classList.remove("bell");
});

// Focus reporting (TERM-03): programs that ask learn when their tab gains or loses focus.

function reportFocus(tab, focused) {
  if (tab?.session && !tab.exited) invoke("session_focus", { id: tab.session, focused });
}

// Keyboard: every key goes to the active tab's session; ⌘ shortcuts go to the menu.

/** Puts the input element at the cursor, so input-method windows open there. */
function placeInput() {
  const cursor = tabs.active?.view.cursor;
  const [row, col] = cursor ?? [grid.rows - 1, 0];
  input.style.left = `calc(var(--pad-x) + ${col} * var(--cell-w))`;
  input.style.top = `calc(var(--pad-y) + ${row} * var(--cell-h))`;
}

/** Sends typing to the active tab's shell, or holds it until the shell is ready (SPL-04). */
function send(data) {
  sendTo(tabs.active, data);
}

function sendTo(tab, data) {
  if (!tab || tab.exited || tab.failed || !data) return;
  // Typing returns the view to the bottom, on a whole line.
  if (tab === tabs.active && scroll.active) resetScroll();
  tab.sends++;
  // Its echo isn't read back (USA-05).
  tab.reader.echo.add(data);
  if (tab.ready && tab.session) invoke("session_input", { id: tab.session, data });
  else holdInput(tab.pending, { text: data });
}

// Which Option keys are down; each is Meta or Character by its setting (TERM-12).
const optionDown = { AltLeft: false, AltRight: false };
let metaDown = false;
/** The key that, held, shows links to click (TERM-11): ⌘ on a Mac, Ctrl elsewhere. */
const COMMAND_KEY = MAC ? "Meta" : "Control";

/**
 * Carries out where a key goes (§6 rule 1), as input.js decides from the window as the key finds
 * it. Heard on the window as the key is captured, before anything else in the page hears it.
 */
function onKey(event) {
  const route = routeKey(event, keySnapshot());
  if (route.splash) splash.dismiss();
  if (route.to === "swallow") {
    event.preventDefault();
    event.stopImmediatePropagation();
    return;
  }
  // Until the window is set up, a key only closes the splash.
  if (!started) return;
  if (route.to === "drag") {
    event.preventDefault();
    event.stopPropagation();
    tabBar.cancelDrag();
    return;
  }
  if (event.key === COMMAND_KEY) {
    metaDown = true;
    if (pointer.inside) hoverLink(pointerCell());
  }
  if (route.zoom) {
    event.preventDefault();
    zoom("zoom-in");
  }
  // The key was aimed elsewhere. Text it types lands in the input, which has the keyboard now;
  // special keys such as ⌃U or ↩ are sent from here.
  if (route.refocus) input.focus();
  if (route.terminal && event.code in optionDown) optionDown[event.code] = true;
  if (route.compose === "count") composeKeydowns++;
  if (route.compose === "cancel") cancelComposition();
  if (route.to === "menu") {
    // The menu itself never hears a shortcut without ⌘ (USA-02).
    event.preventDefault();
    invoke("menu_key", { id: route.menu }).catch((error) => console.warn(error));
  } else if (["copy", "held", "commandLine", "program"].includes(route.to)) {
    tabKeyDown(tabs.active, event, route);
  }
}

/** The window as a key press finds it, for `routeKey`. Until it is set up, only the splash shows. */
function keySnapshot() {
  const snapshot = {
    splash: Boolean(splash?.isOpen),
    dragging: false,
    dialog: false,
    focus: "other",
    keymap: [],
    options: {},
    optionDown: { AltLeft: false, AltRight: false },
    composing: false,
    composeKeydowns: 0,
    tab: null,
    sclOn: false,
  };
  if (!started) return snapshot;
  const focused = document.activeElement;
  let focus = "other";
  if (focused === input) focus = "input";
  else if (findBar.hasFocus()) focus = "find";
  // The error view's buttons take keys of their own (SPL-09).
  else if (focused?.closest(".failure")) focus = "failure";
  return {
    ...snapshot,
    dragging: tabBar.dragging,
    dialog: Boolean(document.querySelector("dialog[open]")),
    focus,
    keymap: store.keymap,
    options: store.settings,
    optionDown: { ...optionDown },
    composing,
    composeKeydowns,
    tab: tabs.active,
    sclOn: store.settings.smartCommandLine,
  };
}

/**
 * A key for the active tab, where `route.to` says: copy mode, held while ↩ waits, the smart
 * command line or the program. Special keys are sent from here; text arrives through the input
 * element instead.
 */
function tabKeyDown(tab, event, route) {
  perf.keyDown(event, route.to === "commandLine" ? "commandLine" : "program");
  const mode = { ...programKeys(tab), optionAsMeta: route.optionAsMeta, layout: store.keyboardLayout };
  // Any key but a modifier closes a note or listing under the line, then acts.
  if (tab && !MODIFIER_KEYS.has(event.key)) closeInfo(tab);
  let taken;
  switch (route.to) {
    case "copy":
      taken = copyKeyDown(tab, event, mode);
      break;
    case "held":
      taken = holdKey(tab, event, mode);
      break;
    default:
      taken = keyDown(tab, event, mode);
  }
  if (taken) event.preventDefault();
}

/**
 * How keys for the program in `tab` are encoded, as it asked: application cursor and keypad
 * modes, and the kitty keyboard protocol (VIM-22).
 */
function programKeys(tab) {
  const mode = tab?.view.mode ?? 0;
  return {
    appCursor: Boolean(mode & MODE.APP_CURSOR),
    appKeypad: Boolean(mode & MODE.APP_KEYPAD),
    disambiguate: Boolean(mode & MODE.KITTY_DISAMBIGUATE),
  };
}

const MODIFIER_KEYS = new Set(["Shift", "Control", "Alt", "Meta", "CapsLock", "Fn"]);

/**
 * What `key`, a keydown or what it held, does in `tab` with `mode`: edits the command line while
 * it edits, else goes to the shell. Whether anything took it; a key nothing takes types text,
 * through the input element.
 */
function keyDown(tab, key, mode) {
  // Should the line fail, the key goes to the shell after it, as below (REL-04).
  if (editsCommandLine(tab)) return guardLine(tab, () => lineKeyDown(tab, key, mode), () => encodeKey(key, mode));
  const bytes = encodeKey(key, mode);
  if (bytes === null) return false;
  sendTo(tab, bytes);
  return true;
}

/** What `key` does on the smart command line, taken by what `lineTarget` says. */
function lineKeyDown(tab, key, mode) {
  const target = lineTarget(key, tab, mode);
  switch (target.to) {
    case "completion":
      completionKey(tab, target.action);
      return true;
    case "search":
      searchKey(tab, target.action);
      return true;
    // Typed keys arrive as text, through the input element (VIM-05).
    case "text":
      return false;
    case "vim":
      vimKey(tab, key, mode);
      return true;
  }
  const line = tab.commandLine;
  const action = keyAction(key, mode, { empty: line.empty, suggestion: line.suggestion, walking: walking(tab) });
  if (!action) return false;
  // Outside Insert mode, keys type nothing.
  if (action.insert && tab.vim && tab.vim.mode !== "insert") return true;
  // Typing and deleting filter the menu and history search (SCL-32, SCL-42); any other key
  // closes them, then acts.
  const filters = Boolean(action.insert) || ["backspace", "delete"].includes(action.edit);
  if (!filters && !action.complete) closeCompletion(tab);
  if (!filters) closeSearch(tab);
  // Any key but ↑, ↓ and Esc ends a walk through the history, keeping what it found (SCL-41).
  if (!action.step && !action.cancel) endWalk(tab);
  commandLineKey(tab, action);
  return true;
}

/**
 * Holds a key pressed while ↩ waits to hear what became of the command, to act on once it has
 * (SCL-61). Whether the line or the shell takes such a key; one neither takes types its text
 * through the input element, which holds it too.
 */
function holdKey(tab, event, mode) {
  const line = tab.commandLine;
  const context = { empty: line.empty, suggestion: line.suggestion, walking: false };
  const taken = keyAction(event, mode, context) !== null || encodeKey(event, mode) !== null;
  if (taken) {
    const { key, code, ctrlKey, altKey, shiftKey, metaKey } = event;
    tab.entering.held.push({ key: { key, code, ctrlKey, altKey, shiftKey, metaKey }, mode });
  }
  return taken;
}

/** Acts on what came while ↩ waited, in order, as if it came now. */
function replay(tab, held) {
  for (const [i, item] of held.entries()) {
    // A ↩ among it waits in turn, and holds the rest.
    if (tab.entering) {
      tab.entering.held.push(...held.slice(i));
      return;
    }
    if ("paste" in item) pasteText(tab, item.paste);
    else if ("text" in item) typeText(tab, item.text);
    else if (!keyDown(tab, item.key, item.mode)) {
      // A key the line took as text, such as Space, goes to the shell as that text.
      typeText(tab, keyAction(item.key, item.mode, { empty: true })?.insert);
    }
  }
}

input.addEventListener("keyup", (event) => {
  if (event.code in optionDown) optionDown[event.code] = false;
});

// While nothing is being typed, the input holds one character, selected: a selection, where an
// empty input would have a caret. WebKit fades a caret in and out with a rendering update on
// every display refresh, even in an invisible input, which alone took an idle window to 3% CPU
// (PERF-08). Typing replaces the character, so the input still takes every kind of typing:
// input methods, dead keys, the character viewer and dictation. A private-use character, which
// no keyboard types.
//
// While VoiceOver runs, the input rests empty instead: VoiceOver would read the selected
// character to the user after every key (USA-05).
const RESTING = "\uE000";
let screenReader = document.documentElement.dataset.screenReader === "on";

store.watch(
  (state) => state.appearance,
  (appearance) => {
    const reading = appearance?.screenReader === "on";
    if (reading === screenReader) return;
    screenReader = reading;
    if (!composing && !typedText()) rest();
  },
);

/** Empties the input, leaving the resting character selected, or nothing for a screen reader. */
function rest() {
  if (screenReader) {
    input.value = "";
    return;
  }
  input.value = RESTING;
  input.setSelectionRange(0, RESTING.length);
}

/** What has been typed into the input. */
function typedText() {
  return input.value.replaceAll(RESTING, "");
}

let composing = false;
// Keys pressed since the composition began; the first one began it.
let composeKeydowns = 0;
let discarding = false;
input.addEventListener("compositionstart", () => {
  composing = true;
  composeKeydowns = 0;
});
input.addEventListener("compositionend", () => {
  composing = false;
  if (!discarding) flushInput();
});
input.addEventListener("input", (event) => {
  if (!discarding && !composing && !event.isComposing) flushInput();
});

/** Ends the composition in progress without sending its text. */
function cancelComposition() {
  discarding = true;
  input.blur();
  input.focus();
  rest();
  composing = false;
  discarding = false;
}

function flushInput() {
  const text = typedText();
  rest();
  const tab = tabs.active;
  // Return is a key, handled before it reaches the input, so a line break here was put in
  // whole, as by a service: it goes the way a paste does, never run on its own (SEC-04).
  const to = routeText(text, { tab, sclOn: store.settings.smartCommandLine });
  if (to === "paste") pasteText(tab, text);
  else if (to !== "none") typeText(tab, text, to);
}

/**
 * Text typed in `tab`: to copy mode while it is on, into its command line while it edits, else to
 * the shell. `to` is where, as input.js says.
 */
function typeText(tab, text, to = tabTarget(tab, store.settings.smartCommandLine)) {
  if (!tab || !text) return;
  if (to === "copy") copyKeys(tab, tab.copy.keys.type(text), text.at(-1));
  else if (to === "held") holdInput(tab.entering.held, { text });
  else if (to === "commandLine") {
    // Should the line fail, the text goes to the shell after it (REL-04).
    guardLine(
      tab,
      () => {
        if (tab.vim) vimType(tab, text);
        else {
          endWalk(tab);
          editCommandLine(tab, (line) => line.insert(text));
        }
      },
      () => text,
    );
  } else sendTo(tab, text);
}

input.addEventListener("paste", (event) => {
  event.preventDefault();
  splash?.dismiss();
  pasteText(tabs.active, event.clipboardData?.getData("text/plain"));
});

/**
 * Pastes what the clipboard holds, for Paste off the Mac, which is the app's own menu item: the
 * system's would take Ctrl+V from the terminal. A text field in front, such as the find field,
 * takes it instead, as the system's Paste would give it.
 */
function pasteFromClipboard() {
  const tab = tabs.active;
  const field = document.activeElement;
  invoke("clipboard_read_text")
    .then((text) => {
      if (!text) return;
      if (field !== input && field?.matches?.("input, textarea")) document.execCommand("insertText", false, text);
      else if (tab) pasteText(tab, text);
    })
    .catch((error) => console.warn(error));
}

function pasteText(tab, text) {
  const to = routePaste(text, { tab, sclOn: store.settings.smartCommandLine });
  if (to === "none") return;
  closeInfo(tab);
  // In copy mode a paste goes into the search being typed, and never to the program.
  if (to === "copy") copyKeys(tab, tab.copy.keys.paste(text));
  // At the prompt, a paste lands in the command line to be looked over, never run (SEC-04). It
  // expands no abbreviation, and undo takes it back whole.
  else if (to === "held") tab.entering.held.push({ paste: text });
  else if (to === "commandLine") {
    const pasted = guardLine(
      tab,
      () => {
        endWalk(tab);
        editCommandLine(tab, (line) => line.insert(text, { paste: true }));
        return true;
      },
      () => null,
    );
    // Should the line fail, the paste goes to the shell after it, still bracketed (REL-04).
    if (!pasted) pasteToShell(tab, text);
  } else pasteToShell(tab, text);
}

/**
 * Asks before a paste the session held back: its program never asked for bracketed paste, so
 * each line would run as it arrived (SEC-04). Sent once the user says so.
 */
async function confirmPaste(tab, text, lines) {
  const confirmed = await confirmDialog(confirmElement, pasteQuestion(lines));
  if (confirmed && tab.session && !tab.exited && !tab.failed) {
    invoke("session_paste", { id: tab.session, text, confirmed: true });
  }
}

function pasteToShell(tab, text) {
  tab.sends++;
  tab.reader.echo.add(text);
  if (tab.ready && tab.session) invoke("session_paste", { id: tab.session, text });
  else holdInput(tab.pending, { paste: text });
}

// The smart command line (§4.6). While a tab's shell waits at its prompt, keys edit the command
// here, and ↩ hands it to the shell to run as shown (SCL-04). Everywhere else, keys go to the
// program untouched (SCL-02). Keys the command line doesn't handle hand the line over to the
// shell's own line editor, as does anything going wrong (REL-04). It edits as line editors do,
// with a click placing the cursor (SCL-60), and ↩ on an unfinished command starts a new line of
// it (SCL-61). Tab completes the word at the cursor, opening a menu when there is a choice to
// make (SCL-30 – SCL-36). ↑, ↓ and ⌃R go through the history (SCL-41, SCL-42). Space, ⌥↩, or a
// completion that ends a word, expands the abbreviation before it, and ↩ the one at the cursor
// (SCL-50). Keys typed before the shell is ready go to its own line editor as they are, and
// expand nothing.
//
// With the Command-line editing setting on Vim (VIM-01), vim.js reads the keys first: Esc, and in
// Normal and Visual mode the keys and typed text that make its commands. What it can't do on the
// line it hands back as effects, carried out here: walking and searching the history, running
// the command, and yanking to and putting from the system clipboard or a register (VIM-07).

/** Whether the smart command line is on for `tab`, by the setting and the tab (SCL-06). */
function commandLineOn(tab) {
  return keymapFor(tab, store.settings) !== null;
}

/** Whether keys for `tab` go to its smart command line. */
function editsCommandLine(tab) {
  return editsLine(tab, store.settings.smartCommandLine);
}

// Turned off, the smart command line hands what it held to the shells (SCL-06): whatever it
// edited before the setting changed.
store.watch(
  (state) => state.settings.smartCommandLine,
  (on, wasOn) => {
    if (on) return;
    for (const tab of tabs.tabs) if (editsLine(tab, wasOn) && !tab.commandLine.empty) handOff(tab, "");
  },
);

/**
 * Draws the tab's command line while it edits, else takes it away. With Vim's keys on, the
 * cursor's shape and the indicator show the mode (VIM-04, UI-05).
 */
function showCommandLine(tab) {
  if (!lineGuard.running) return guardLine(tab, () => showCommandLine(tab));
  const editing = editsCommandLine(tab);
  tab.view.setCommandLine(editing ? tab.commandLine : null, { shape: editing ? tab.vim?.shape : null });
  tab.reader.changed();
  if (editing && tab === tabs.active) perf.drawn();
  const vimMode = editing && tab.vim ? tab.vim.indicator : null;
  if (tab.indicators.vimMode !== vimMode) {
    // Said as the mode changes, as its indicator shows it, but not as editing starts (USA-05).
    if (tab === tabs.active && tab.indicators.vimMode && vimMode) {
      afterPaint(() => announcer.say(`${vimMode[0].toUpperCase()}${vimMode.slice(1)} mode`));
    }
    tab.indicators.vimMode = vimMode;
    if (tab === tabs.active) indicators.render(tab.indicators);
  }
  if (tab === tabs.active) {
    overlays.layout();
    placeInput();
  }
}

function commandLineKey(tab, action) {
  if (action.edit) {
    editCommandLine(tab, (line) => line.edit(action.edit));
    // ⌥↩ ends the word before it, as Space does.
    if (action.edit === "newline") expandBefore(tab, tab.commandLine.cursor - 1);
  } else if (action.insert) {
    editCommandLine(tab, (line) => line.insert(action.insert));
    // Typed into history search, the line is the query: nothing expands there.
    if (action.expand && !tab.search) expandBefore(tab, tab.commandLine.cursor - 1);
  }
  else if (action.complete) complete(tab, action.complete);
  else if (action.step) stepHistory(tab, action.step);
  else if (action.cancel) endWalk(tab, { restore: true });
  else if (action.search) openSearch(tab);
  else if (action.run) runCommandLine(tab);
  else if (action.key) sendLine(tab, { type: "key", key: action.key });
  else if (action.pass) {
    tab.line = { ...tab.line, state: "native" };
    sendTo(tab, action.pass);
    lineChanged(tab);
  }
  else if (action.handOff) handOff(tab, action.handOff);
  else if (action.sudo) toggleSudo(tab);
  else if (action.editor) editInEditor(tab);
  else if (action.manual) openManual(tab);
  else if (action.describe) describeCommand(tab);
  else if (action.list) listDirectory(tab);
  else if (action.dir) stepDirectory(tab, action.dir);
}

/**
 * Changes the line with `change`, then draws it and asks about it. Guarded: should anything in
 * it fail, the line as it was goes to the shell's own line editor (REL-04).
 */
function editCommandLine(tab, change) {
  if (!lineGuard.running) return guardLine(tab, () => editCommandLine(tab, change));
  const before = tab.commandLine.text;
  change(tab.commandLine);
  // In Vim's Normal mode the cursor rests on a character, wherever the change put it.
  tab.vim?.settle(tab.commandLine);
  // Typing returns the view to the bottom (TERM-07).
  if (scroll.active) resetScroll();
  if (tab.view.offset > 0) invoke("session_scroll", { id: tab.session, delta: 0, toBottom: true });
  // Asked before the line is drawn, so the answers have longest to come before the frame that
  // shows the key, and come in that frame (PERF-03).
  const changed = tab.commandLine.text !== before;
  if (changed) {
    requestHighlight(tab);
    requestSuggestion(tab);
  }
  showCommandLine(tab);
  if (changed) {
    if (tab.completion) requestCompletion(tab, { filtering: true });
    if (tab.search) requestSearch(tab);
  }
}

/**
 * Asks for the most likely command for the line as it now stands (SCL-10). The suggestion shown
 * meanwhile stays while the text still begins it. An answer shows only if the line is still the
 * one asked about, at the same prompt.
 */
function requestSuggestion(tab) {
  const { text } = tab.commandLine;
  const { seq } = tab.line;
  const request = ++tab.suggestions;
  // The menu and history search show the choices instead, and a walk through the history shows
  // what it found, so no suggestion shows with them.
  const quiet = () => tab.completion || tab.search || walking(tab);
  if (!text.trim() || quiet()) {
    tab.commandLine.suggest(null);
    return;
  }
  const since = perf.since();
  invoke("command_line_suggest", { session: tab.session, text })
    .then((command) => {
      const current = request === tab.suggestions && tab.line.seq === seq && tab.commandLine.text === text;
      if (!current || !editsCommandLine(tab) || quiet()) return;
      guardLine(tab, () => {
        tab.commandLine.suggest(command);
        showCommandLine(tab);
      });
      if (command) perf.replied("suggestion", since);
    })
    .catch((error) => console.warn(error));
}

/**
 * Asks for the highlighting of the line as it now stands (SCL-20 – SCL-23). Meanwhile the last
 * one is drawn moved onto the new text. Answers may come out of order: one older than the one
 * shown is dropped, but one for text that has changed since is still the newest there is, and
 * is drawn moved on too. Only answers about this prompt count.
 */
function requestHighlight(tab) {
  const { text } = tab.commandLine;
  const { seq } = tab.line;
  const request = ++tab.highlights;
  if (!text.trim()) return;
  const since = perf.since();
  invoke("command_line_highlight", { session: tab.session, text })
    .then((highlight) => {
      const current = request > tab.highlightShown && tab.line.seq === seq;
      if (!current || !editsCommandLine(tab) || tab.commandLine.empty) return;
      tab.highlightShown = request;
      guardLine(tab, () => {
        tab.commandLine.highlight(highlight, text);
        showCommandLine(tab);
      });
      perf.replied("highlight", since);
    })
    .catch((error) => console.warn(error));
}

/**
 * Tab, or ⇧Tab: with the menu open, the next or previous candidate; else the word at the cursor
 * completed (SCL-31).
 */
function complete(tab, delta) {
  if (tab.completion) completionKey(tab, { move: delta });
  else requestCompletion(tab);
}

/**
 * Asks for the completions of the word at the cursor. On Tab, one candidate, or the start
 * several share, goes into the line at once, and a choice opens the menu (SCL-31). While the
 * menu is open, the answer for the word as it now stands filters it (SCL-32); a word that moved,
 * as when a space ends it, closes the menu. An answer counts only if the line, the cursor and
 * the prompt are still the ones asked about.
 */
function requestCompletion(tab, { filtering = false } = {}) {
  const { text, cursor } = tab.commandLine;
  const { seq } = tab.line;
  const request = ++tab.completions;
  // Tab is timed from its own press; filtering, from the key that changed the word.
  const since = filtering ? perf.since() : performance.now();
  invoke("command_line_complete", { session: tab.session, text, cursor })
    .then((completion) => {
      const line = tab.commandLine;
      const current =
        request === tab.completions && tab.line.seq === seq && line.text === text && line.cursor === cursor;
      if (!current || !editsCommandLine(tab)) return;
      guardLine(tab, () => completed(tab, completion, { filtering, since }));
    })
    .catch((error) => console.warn(error));
}

/** Acts on the completions of the word at the cursor, asked for as it now stands. */
function completed(tab, completion, { filtering, since }) {
  if (filtering) {
    if (!tab.completion) return;
    if (completion?.start !== tab.completion.start) closeCompletion(tab);
    else {
      tab.completion.update(completion);
      showCompletion(tab);
      perf.replied("completion-filter", since);
    }
  } else if (completion?.insert != null) {
    editCommandLine(tab, (line) => line.replace(completion.start, completion.end, completion.insert));
    if (completion.insert.endsWith(" ")) expandBefore(tab, tab.commandLine.cursor - 1);
  } else if (completion?.candidates.length > 1) {
    tab.completion = new CompletionMenu(completion);
    tab.commandLine.suggest(null);
    showCommandLine(tab);
    showCompletion(tab);
    perf.replied("completion", since);
  } else if (!completion?.candidates.length) {
    // Nothing to complete it with, as a shell would say.
    ring(tab);
  }
}

/** A key the open menu takes: moving through it, taking the selected candidate, or closing. */
function completionKey(tab, action) {
  const menu = tab.completion;
  if (action.accept) acceptCompletion(tab);
  else if (action.close) closeCompletion(tab);
  else {
    if (action.move) menu.move(action.move);
    else menu.moveRow(action.moveRow, menuLayout(menu).columns);
    showCompletion(tab);
  }
}

/** Puts the selected candidate in place of the word, closing the menu. */
function acceptCompletion(tab) {
  const chosen = tab.completion.chosen;
  closeCompletion(tab);
  if (!chosen) return;
  const end = Math.max(chosen.start, tab.commandLine.cursor);
  editCommandLine(tab, (line) => line.replace(chosen.start, end, chosen.text));
  if (chosen.text.endsWith(" ")) expandBefore(tab, tab.commandLine.cursor - 1);
}

/** Closes the tab's menu, if open; the suggestion may show again. */
/**
 * Points screen readers from the input to the list open below the command line, and to its
 * selected option, or to none (USA-05).
 */
function pointInput(list = null, selectedId = null) {
  if (list) {
    input.setAttribute("aria-autocomplete", "list");
    input.setAttribute("aria-controls", list.id);
  } else {
    input.removeAttribute("aria-autocomplete");
    input.removeAttribute("aria-controls");
  }
  if (selectedId) input.setAttribute("aria-activedescendant", selectedId);
  else input.removeAttribute("aria-activedescendant");
}

function closeCompletion(tab) {
  if (!tab.completion) return;
  tab.completion = null;
  tab.completions++;
  if (completionView.owner === tab) {
    completionView.owner = null;
    overlays.hide("completion");
    pointInput();
  }
  if (editsCommandLine(tab)) requestSuggestion(tab);
}

function menuLayout(menu) {
  return layoutMenu(menu, { cols: grid.cols, maxRows: Math.max(1, store.settings.completionMenuRows ?? 10) });
}

/** Draws the active tab's menu below the command line (UI-04), keeping the selection in sight. */
function showCompletion(tab) {
  if (tab !== tabs.active || !tab.completion) return;
  const layout = menuLayout(tab.completion);
  tab.completion.top = layout.top;
  completionView.owner = tab;
  pointInput(completionView.element, completionView.render(tab.completion, layout));
  // One extra row covers the menu's padding and border.
  overlays.show("completion", completionView.element, { anchor: "below", height: layout.height + 1 });
}

// Vim mode (§4.7.1). Its keys and typed text go to the tab's `Vim`, which edits the line and
// says what else to do. Yanked and deleted text goes to the system clipboard, or to a register the
// window's tabs share, by the setting (VIM-07). Either way the register remembers whether the
// text was whole lines; text put from the clipboard that someone else wrote is whole lines when
// it ends with a line break, as in Vim.

/** The text Vim mode yanked or deleted last: `{text, linewise}`, or null. */
let register = null;

/**
 * Turns Vim's keys on or off in `tab`, by the Command-line editing setting (VIM-01). They are on
 * only while the tab's smart command line is: without it there is no Vim (ARC-04).
 */
function syncVim(tab) {
  const on = keymapFor(tab, store.settings) === "vim";
  if (on && !tab.vim) {
    tab.vim = new Vim();
    tab.vim.reset(tab.commandLine, store.settings.vimStartMode);
  } else if (!on && tab.vim) {
    tab.vim = null;
    tab.commandLine.onChar = false;
    tab.commandLine.select(null);
  }
  tab.vim?.setEscapeKeys(store.settings.vimEscapeKeys);
}

// Any change to the settings closes menus and searches, which may show it, and brings Vim's keys
// in line with it.
store.watch(
  (state) => state.settings,
  () => {
    for (const tab of tabs.tabs) {
      closeCompletion(tab);
      closeSearch(tab);
      syncVim(tab);
    }
  },
);

/** A key press Vim takes (VIM-03, VIM-05). */
function vimKey(tab, event, mode) {
  closeCompletion(tab);
  closeSearch(tab);
  const context = { walking: walking(tab), optionAsMeta: mode.optionAsMeta };
  let effects = [];
  editCommandLine(tab, (line) => {
    effects = tab.vim.keydown(event, line, context);
  });
  vimEffects(tab, effects);
}

/** Text typed with Vim's keys on: inserted in Insert mode, else read as keys. */
function vimType(tab, text) {
  const vim = tab.vim;
  if (vim.mode !== "insert") closeCompletion(tab);
  const context = { walking: walking(tab) };
  let effects = [];
  editCommandLine(tab, (line) => {
    effects = vim.type(text, line, context);
  });
  vimEffects(tab, effects);
}

/** Carries out what Vim asked for, in order (see vim.js). */
function vimEffects(tab, effects) {
  // Any key but those stepping through the history ends a walk through it, keeping what it
  // found (SCL-41).
  if (!effects.some((effect) => effect.step || effect.history || effect.cancel)) endWalk(tab);
  for (const effect of effects) {
    if (effect.step) stepHistory(tab, effect.step);
    else if (effect.history) stepHistory(tab, effect.history, { lines: false });
    else if (effect.cancel) endWalk(tab, { restore: true });
    else if (effect.search) openSearch(tab);
    else if (effect.run) runCommandLine(tab);
    else if (effect.write) keepText(effect.write);
    else if (effect.put) putText(tab, effect.put);
    else if (effect.type) typeText(tab, effect.type);
  }
}

/** Keeps yanked or deleted text for put: on the clipboard, or in the register (VIM-07). */
function keepText(kept) {
  register = kept;
  if (store.settings.vimClipboard !== "registers") {
    invoke("clipboard_write_text", { text: kept.text }).catch((error) => console.warn(error));
  }
}

/**
 * Puts the kept text, as `p` and `P` ask (VIM-07). The clipboard is read only now, on the user's
 * key (SEC-05). Keys pressed meanwhile wait, as they do while ↩ does (SCL-61), so they act in
 * the order they came.
 */
function putText(tab, options) {
  const put = (content) => {
    let effects = [];
    editCommandLine(tab, (line) => {
      effects = tab.vim.put(line, content, options);
    });
    vimEffects(tab, effects);
  };
  if (store.settings.vimClipboard === "registers") {
    put(register);
    return;
  }
  const { seq } = tab.line;
  const waiting = { held: [] };
  tab.entering = waiting;
  const finish = (content) => {
    clearTimeout(late);
    if (tab.entering !== waiting) return;
    tab.entering = null;
    if (tab.line.seq === seq && tab.vim && editsCommandLine(tab)) guardLine(tab, () => put(content));
    replay(tab, waiting.held);
  };
  // The keys held meanwhile go on without it, should the clipboard not answer in time.
  const late = setTimeout(() => finish(null), ANSWER_TIMEOUT_MS);
  invoke("clipboard_read_text")
    .then((text) => ({ text, linewise: register?.text === text ? register.linewise : text.endsWith("\n") }))
    .catch((error) => {
      console.warn(error);
      return null;
    })
    .then(finish);
}

// History (SCL-40 – SCL-47). ↑ and ↓ move between the lines of a command of several, then walk
// through the commands holding the text typed, the tab's own before the others, one more from the
// backend at a time. ⌃R opens history search below the command line, where the completion menu
// goes too, so only one of them is open at a time.

/** Whether ↑ and ↓ are walking through the history: the line still shows what the walk found. */
function walking(tab) {
  return Boolean(tab.walk) && tab.commandLine.text === tab.walk.shown;
}

/**
 * ↑ (-1) or ↓ (1): to the line above or below in a command of several, else to the next older or
 * newer command holding the text typed (SCL-41). Past the newest, the line is back as typed; with
 * nothing older, the bell rings, as Tab does with nothing to complete. Without `lines`, as Vim's
 * `n` and `N` go, straight through the history.
 */
function stepHistory(tab, delta, { lines = true } = {}) {
  const line = tab.commandLine;
  // ↓ before anything was found has nothing newer to go to: it moves between lines as usual.
  if (!walking(tab) || (delta > 0 && tab.walk.index < 0)) {
    tab.walk = null;
    if (lines && (delta < 0 ? !line.onFirstLine : !line.onLastLine)) {
      editCommandLine(tab, (line) => line.edit(delta < 0 ? "up" : "down"));
      return;
    }
    if (delta > 0) return;
    tab.walk = new HistoryWalk(line.text, line.cursor);
  }
  const walk = tab.walk;
  if (walk.pending) return;
  if (delta > 0) {
    const next = walk.newer();
    if (next?.cmd != null) showStep(tab, next.cmd);
    else if (next) endWalk(tab, { restore: true });
    return;
  }
  const next = walk.older();
  if (!next) ring(tab);
  else if (next.cmd != null) showStep(tab, next.cmd);
  else {
    walk.pending = true;
    const { seq } = tab.line;
    invoke("command_line_history_step", { session: tab.session, query: walk.query, before: next.fetch })
      .then((step) => {
        walk.pending = false;
        if (tab.walk !== walk || tab.line.seq !== seq || !walking(tab) || !editsCommandLine(tab)) return;
        guardLine(tab, () => {
          const cmd = walk.add(step);
          if (cmd == null) ring(tab);
          else showStep(tab, cmd);
        });
      })
      .catch((error) => {
        walk.pending = false;
        console.warn(error);
      });
  }
}

/** Shows `cmd`, which the walk found, with the typed text marked in it and the cursor at its end. */
function showStep(tab, cmd) {
  const walk = tab.walk;
  walk.shown = cmd;
  // A walk is one step for undo, however far it goes.
  editCommandLine(tab, (line) => {
    line.replace(0, line.text.length, cmd, "walk");
    line.mark(walk.matchRange(cmd));
  });
}

/** Ends the tab's walk through the history, keeping the line as it is, or as typed (Esc). */
function endWalk(tab, { restore = false } = {}) {
  const walk = tab.walk;
  if (!walk) return;
  tab.walk = null;
  if (restore) {
    const { text, cursor } = walk.original;
    editCommandLine(tab, (line) => {
      line.replace(0, line.text.length, text, "walk");
      line.cursor = cursor;
      line.mark(null);
    });
    return;
  }
  if (!editsCommandLine(tab)) return;
  tab.commandLine.mark(null);
  showCommandLine(tab);
  requestSuggestion(tab);
}

/** ⌃R: opens history search for the line as typed (SCL-42). */
function openSearch(tab) {
  closeCompletion(tab);
  endWalk(tab);
  tab.search = new HistorySearch();
  tab.commandLine.suggest(null);
  showCommandLine(tab);
  requestSearch(tab);
}

/**
 * Asks for the commands matching the line as it now stands. An answer counts only if the search,
 * the line and the prompt are still the ones asked about.
 */
function requestSearch(tab) {
  const search = tab.search;
  const query = tab.commandLine.text;
  const { seq } = tab.line;
  const request = ++tab.searches;
  invoke("command_line_history_search", { query, limit: search.limit })
    .then((result) => {
      const current =
        request === tab.searches && tab.search === search && tab.line.seq === seq && tab.commandLine.text === query;
      if (!current || !editsCommandLine(tab)) return;
      guardLine(tab, () => {
        search.update(result, query);
        showSearch(tab);
      });
    })
    .catch((error) => console.warn(error));
}

/** A key history search takes: moving, taking the selected command, deleting it, or closing. */
function searchKey(tab, action) {
  const search = tab.search;
  if (action.accept) acceptSearch(tab);
  else if (action.close) closeSearch(tab);
  else if (action.remove) deleteFromHistory(tab);
  else {
    search.move(action.move ?? action.page * searchLayout(search).rows.length);
    if (search.wantsMore) {
      search.askMore();
      requestSearch(tab);
    }
    showSearch(tab);
  }
}

/** Puts the selected command in the line, without running it, and closes the search. */
function acceptSearch(tab) {
  const chosen = tab.search.chosen;
  closeSearch(tab);
  if (chosen != null) editCommandLine(tab, (line) => line.replace(0, line.text.length, chosen));
}

/** Deletes the selected command from the history (SCL-44); every open search hears of it. */
function deleteFromHistory(tab) {
  const chosen = tab.search.chosen;
  if (chosen == null) return;
  invoke("command_line_history_delete", { cmd: chosen }).catch((error) => console.warn(error));
  tab.search.remove(chosen);
  showSearch(tab);
}

/** Closes the tab's history search, if open; the suggestion may show again. */
function closeSearch(tab) {
  if (!tab.search) return;
  tab.search = null;
  tab.searches++;
  if (historyView.owner === tab) {
    historyView.owner = null;
    overlays.hide("history");
    pointInput();
  }
  // Opened with `/` from Vim's Normal mode, it goes back there.
  if (tab.vim?.leaveSearch(tab.commandLine) && editsCommandLine(tab)) showCommandLine(tab);
  if (editsCommandLine(tab)) requestSuggestion(tab);
}

function searchLayout(search) {
  const maxRows = Math.max(1, store.settings.completionMenuRows ?? 10);
  return layoutSearch(search, { cols: grid.cols, maxRows, now: Date.now() / 1000 });
}

/** Draws the active tab's history search below the command line (UI-04). */
function showSearch(tab) {
  if (tab !== tabs.active || !tab.search) return;
  const layout = searchLayout(tab.search);
  tab.search.top = layout.top;
  historyView.owner = tab;
  pointInput(historyView.element, historyView.render(tab.search, layout));
  // One extra row covers the list's padding and border.
  overlays.show("history", historyView.element, { anchor: "below", height: layout.height + 1 });
}

/** Asks before forgetting every command (SCL-44), as Settings does too. */
async function clearHistory() {
  const confirmed = await confirmDialog(confirmElement, {
    title: "Clear all history?",
    message:
      "Twominal forgets every command it has kept, in every tab and window. The shell's own history files are left as they are.",
    confirm: "Clear History",
  });
  if (confirmed) invoke("command_line_history_clear").catch((error) => console.warn(error));
}

/** Once, after the welcome: offers to import the user's zsh and bash history (SCL-46). */
async function offerImport() {
  const files = await invoke("history_import_offer");
  // Another dialog is up: the offer waits for the next launch.
  if (!files.length || confirmElement.open) return;
  const counts = files.map(({ path, count }) => `${count.toLocaleString("en-US")} in ${path}`);
  const found = counts.length > 1 ? `${counts.slice(0, -1).join(", ")} and ${counts.at(-1)}` : counts[0];
  const one = files.length === 1 && files[0].count === 1;
  const confirmed = await confirmDialog(confirmElement, {
    title: "Import your shell history?",
    message: `Twominal found ${one ? "a command" : "commands"} you ran before: ${found}. Imported, they come up in suggestions, with ↑ and with ${MAC ? "⌃R" : "Ctrl+R"}. The files are left as they are.`,
    confirm: "Import",
    cancel: "Not Now",
  });
  await invoke(confirmed ? "history_import" : "history_import_declined");
}

/**
 * Asks whether the word ending at `end`, which a space now follows, is an abbreviation that
 * expands there (SCL-50). Only the shell's syntax can say, so the backend does (ARC-05), at once.
 * The expansion goes on the line while it still starts as it did, at the same prompt, edited
 * rather than searched or walked through the history; until then ↩ has it expanded with the
 * command.
 */
function expandBefore(tab, end) {
  const line = tab.commandLine;
  if (end < 0 || !mayExpand(line.text.slice(0, end), store.settings.abbreviations)) return;
  const { text } = line;
  const { seq } = tab.line;
  const asked = line.awaitExpansion(end);
  invoke("command_line_expand", { session: tab.session, text, end })
    .then((found) => {
      const current =
        tab.line.seq === seq && editsCommandLine(tab) && !tab.search && !walking(tab) && line.text.startsWith(asked.prefix);
      if (!found || !current) {
        line.settle(asked, null);
        return;
      }
      // A menu open meanwhile was for the line before the expansion.
      guardLine(tab, () => {
        closeCompletion(tab);
        editCommandLine(tab, (line) => line.settle(asked, found));
      });
    })
    .catch((error) => {
      line.settle(asked, null);
      console.warn(error);
    });
}

/**
 * ↩: hands the command to the shell to run, with the abbreviation at the cursor expanded on the
 * way, and any a Space asked about whose answer hasn't come (SCL-50, SCL-51), unless `expand` is
 * false. The shell shows the command in full as it runs it, and the history keeps it so. An
 * unfinished command, which the shell would ask to go on with, starts a new line of it instead
 * (SCL-61). Only the shell's syntax can tell, so the backend says, at once; keys typed meanwhile
 * are held, and act after, going to the shell when the command ran.
 */
function runCommandLine(tab, { expand = true } = {}) {
  const line = tab.commandLine;
  const { text } = line;
  const { seq } = tab.line;
  // A cursor resting on a character, as in Vim's Normal mode, ends the word holding it.
  const at = line.onChar && text[line.cursor] !== "\n" ? nextBoundary(text, line.cursor) : line.cursor;
  const ends = expand ? [at, ...line.pendingEnds] : [];
  const entering = { held: [], run: true };
  tab.entering = entering;
  if (scroll.active) resetScroll();
  tab.sends++;
  // The shell echoes the command it runs, which isn't read back (USA-05).
  tab.reader.echo.add(text);
  // Without an answer in time, the shell's own line editor takes the line and runs it. Should the
  // answer come after all, the backend has run the command at most once, as this prompt's.
  const late = setTimeout(() => {
    if (tab.entering !== entering) return;
    reportFailure("↩ on the smart command line had no answer", new Error(`none in ${ANSWER_TIMEOUT_MS} ms`));
    tab.entering = null;
    if (tab.line.seq === seq && editsCommandLine(tab)) handOff(tab, "\r");
    replay(tab, entering.held);
  }, ANSWER_TIMEOUT_MS);
  invoke("command_line_run", { session: tab.session, seq, text, expand: ends })
    .then((entered) => {
      clearTimeout(late);
      if (tab.entering !== entering) return;
      tab.entering = null;
      if (entered === "newline") {
        if (tab.line.seq === seq && editsCommandLine(tab)) {
          // From Vim's Normal mode the command goes on at its end, in Insert mode.
          tab.vim?.continueLine(tab.commandLine);
          commandLineKey(tab, { edit: "newline" });
        }
      } else if (tab.line.seq === seq) {
        tab.walk = null;
        line.clear();
        if (tab.line.state === "prompt") tab.line = { ...tab.line, state: "busy" };
        lineChanged(tab);
      }
      replay(tab, entering.held);
    })
    .catch((error) => {
      clearTimeout(late);
      console.warn("The command didn’t reach the shell; its own line editor takes it.", error);
      if (tab.entering !== entering) return;
      tab.entering = null;
      if (tab.line.seq === seq && editsCommandLine(tab)) handOff(tab, "\r");
      replay(tab, entering.held);
    });
}

/**
 * ⌘Z, or ⇧⌘Z for `redo`: back or forward a step on the command line, an abbreviation's expansion
 * included (SCL-51, SCL-60). A dialog's fields and the find bar get no undo from here: WebKit's
 * undo is one for the whole page, and could bring back keys typed through the input element.
 */
function undo(tab, redo = false) {
  if (document.querySelector("dialog[open]") || findBar.hasFocus() || !editsCommandLine(tab) || tab.entering) return;
  closeCompletion(tab);
  endWalk(tab);
  editCommandLine(tab, (line) => (redo ? line.redo() : line.undo()));
}

// REL-04: each step of the smart command line runs guarded: what a key, typing, a paste or an
// answer does to the line, and drawing it. A step that throws gives the line as it stood before
// the step to the shell's own line editor, followed by what the step met, a key, say, so the
// shell edits the rest of this prompt as if the smart command line were off; the next prompt
// starts afresh. Each such failure is reported (REL-05).

const lineGuard = new Guard();

/** How long ↩ and putting from the clipboard wait for an answer before going on without it. */
const ANSWER_TIMEOUT_MS = 1000;

/**
 * Keeps a report of a failure the page caught, on this Mac only (REL-05): at most 10 in the
 * life of the page.
 */
const reportFailure = reporter((what, message, stack) => {
  invoke("report_failure", { what, message, stack }).catch((error) => console.warn(error));
}, 10);

window.addEventListener("error", (event) => reportFailure("An error nothing caught", event.error ?? event.message));
window.addEventListener("unhandledrejection", (event) => reportFailure("A failure nothing caught", event.reason));

/**
 * Runs `act`, a step of the smart command line in `tab`, and returns what it returns. Should it
 * throw, the line goes to the shell's own line editor as it was before the step, followed by
 * `key()`: what the step met, as the shell takes it, or null if there is none. Unless the step
 * sent something to the shell first, and so got as far as acting on it. Then the step returns
 * whether something took the key: one nothing took types its text through the input element,
 * which goes to the shell.
 */
function guardLine(tab, act, key = () => "") {
  if (lineGuard.running || !tab) return act();
  const line = tab.commandLine.snapshot();
  const sends = tab.sends;
  return lineGuard.run(act, (error) => {
    let bytes = "";
    if (tab.sends === sends) {
      try {
        bytes = key();
      } catch (failure) {
        console.warn(failure);
      }
    }
    fallBack(tab, error, line, bytes ?? "");
    return bytes !== null;
  });
}

/**
 * After a step failed: the line `line` to the shell's own line editor, then `key`. A command
 * sent to run runs as it would have, the keys after it held until it has.
 */
function fallBack(tab, error, line, key) {
  console.warn("The smart command line failed; the shell’s own line editor takes this prompt.", error);
  reportFailure("The smart command line failed, and the shell’s own line editor took the line", error);
  const attempt = (step) => {
    try {
      step();
    } catch (failure) {
      console.warn(failure);
    }
  };
  attempt(() => closeCompletion(tab));
  attempt(() => closeSearch(tab));
  attempt(() => closeInfo(tab));
  tab.walk = null;
  if (tab.entering?.run) return;
  // Keys held for something else, such as the clipboard, wait no more.
  const held = tab.entering?.held ?? [];
  tab.entering = null;
  if (tab.line.state === "prompt") {
    tab.line = { ...tab.line, state: "native" };
    sendLine(tab, { type: "handOff", before: line.before, after: line.after, key });
    attempt(() => tab.commandLine.clear());
  } else if (key) {
    sendTo(tab, key);
  }
  attempt(() => lineChanged(tab));
  attempt(() => replay(tab, held));
}

/** Gives the line to the shell's own line editor, then sends `key`: the shell edits from here. */
function handOff(tab, key) {
  const { before, after } = tab.commandLine;
  tab.walk = null;
  tab.commandLine.clear();
  tab.line = { ...tab.line, state: "native" };
  sendLine(tab, { type: "handOff", before, after, key });
  lineChanged(tab);
}

/** Sends what the smart command line finished, for this prompt only (REL-04). */
function sendLine(tab, action) {
  if (scroll.active) resetScroll();
  tab.sends++;
  if (action.type === "handOff") tab.reader.echo.add(action.before + action.after);
  invoke("session_command_line", { id: tab.session, seq: tab.line.seq, action }).catch((error) => console.warn(error));
}

// Shortcuts beside the line (SCL-62 – SCL-66). ⌥S puts `sudo` before the command. ⌥E and ⌥H run
// the editor and `man` at the shell's prompt, in the terminal, after which the shell gives the
// same line back. ⌥W and ⌥L show what they find under the line, which stays as it is. ⌥← and ⌥→
// on an empty line go back and forth through the directories the prompt was in. An answer counts
// only at the same prompt, and only while nothing has happened since.

/** A request that counts while `tab` is at the same prompt and nothing has happened since. */
function asking(tab) {
  const request = ++tab.infos;
  const { seq } = tab.line;
  return () => request === tab.infos && tab.line.seq === seq && editsCommandLine(tab);
}

/** ⌥S: `sudo` before the command, or taken away; on an empty line, before the last one run. */
function toggleSudo(tab) {
  if (!tab.commandLine.empty) {
    editCommandLine(tab, (line) => line.toggleSudo());
    return;
  }
  const current = asking(tab);
  invoke("command_line_history_step", { session: tab.session, query: "", before: null })
    .then((step) => {
      if (!current() || !tab.commandLine.empty) return;
      if (step) editCommandLine(tab, (line) => line.toggleSudo(step.cmd));
      else ring(tab);
    })
    .catch((error) => console.warn(error));
}

/**
 * ⌥E: the command in the editor the shell's `VISUAL` or `EDITOR` names, run at its prompt. What
 * the editor leaves takes the line's place, as a step undo takes back, and doesn't run (SCL-63).
 */
function editInEditor(tab) {
  const { seq } = tab.line;
  invoke("command_line_edit", { session: tab.session, text: tab.commandLine.text })
    .then((edited) => {
      if (edited == null) return;
      whenBack(tab, seq, () => {
        if (edited !== tab.commandLine.text) editCommandLine(tab, (line) => line.replace(0, line.text.length, edited));
      });
    })
    .catch((error) => whenBack(tab, seq, () => showInfo(tab, notePanel("The editor didn’t run:", String(error)))));
}

/** Runs `then` once `tab` edits its line at prompt `seq` again: now, or when a program run beside it ends. */
function whenBack(tab, seq, then) {
  if (tab.line.seq !== seq) return;
  if (editsCommandLine(tab)) then();
  else tab.resumed = { seq, then };
}

/** ⌥H or F1: the manual page of the command at the cursor, shown by `man` (SCL-64). */
function openManual(tab) {
  const current = asking(tab);
  const { text, cursor } = tab.commandLine;
  invoke("command_line_manual", { session: tab.session, text, cursor })
    .then((manual) => {
      if (!current()) return;
      if (manual.type === "notFound") showInfo(tab, notePanel(manual.name, "has no manual page"));
      else if (manual.type === "noCommand") ring(tab);
    })
    .catch((error) => console.warn(error));
}

/** ⌥W: what the command at the cursor is, in a line under it (SCL-64). */
function describeCommand(tab) {
  const current = asking(tab);
  const { text, cursor } = tab.commandLine;
  invoke("command_line_describe", { session: tab.session, text, cursor })
    .then((found) => {
      if (!current()) return;
      if (found) showInfo(tab, notePanel(found.name, found.description ?? "has no description"));
      else ring(tab);
    })
    .catch((error) => console.warn(error));
}

/** ⌥L: what the directory at the cursor holds, or the shell's own, under the line (SCL-65). */
function listDirectory(tab) {
  const current = asking(tab);
  const { text, cursor } = tab.commandLine;
  invoke("command_line_list", { session: tab.session, text, cursor })
    .then((listing) => {
      if (current()) showInfo(tab, listingPanel(listing));
    })
    .catch((error) => {
      if (current()) showInfo(tab, notePanel(String(error)));
    });
}

/**
 * ⌥← (-1) or ⌥→ (1) on an empty line: `cd` to the directory before or after this one among those
 * the prompt was in, shown on the line and run as typed (SCL-66).
 */
function stepDirectory(tab, delta) {
  const current = asking(tab);
  invoke("command_line_directory", { session: tab.session, back: delta < 0 })
    .then((command) => {
      if (!current() || !tab.commandLine.empty) return;
      if (!command) {
        ring(tab);
        return;
      }
      editCommandLine(tab, (line) => line.insert(command));
      runCommandLine(tab, { expand: false });
    })
    .catch((error) => console.warn(error));
}

/** Shows `panel` under the tab's line (UI-04), where the menu and history search go. */
function showInfo(tab, panel) {
  closeCompletion(tab);
  closeSearch(tab);
  tab.info = panel;
  renderInfo(tab);
}

function renderInfo(tab) {
  if (tab !== tabs.active || !tab.info) return;
  const maxRows = Math.max(1, store.settings.completionMenuRows ?? 10);
  const layout = layoutPanel(tab.info, { cols: grid.cols, maxRows });
  infoView.owner = tab;
  infoView.render(layout);
  // One extra row covers the panel's padding and border.
  overlays.show("info", infoView.element, { anchor: "below", height: layout.height + 1 });
}

/** Closes the tab's note or listing, if open; an answer still to come won't show. */
function closeInfo(tab) {
  tab.infos++;
  if (!tab.info) return;
  tab.info = null;
  if (infoView.owner === tab) {
    infoView.owner = null;
    overlays.hide("info");
  }
}

/**
 * A click on the command line's rows puts its cursor at the nearest place between characters
 * (SCL-60), as a move: before the text, at its start; past it, or on a row of the suggestion
 * only, at its end. Whether it did; elsewhere, a click selects.
 */
function placeCursor(tab, at) {
  const layout = tab.view.lineLayout;
  if (!editsCommandLine(tab) || tab.entering || !layout || tab.view.offset > 0) return false;
  const rows = Math.max(layout.height, layout.rows.length);
  if (at.row < layout.row || at.row >= layout.row + rows) return false;
  const index = indexAtCell(tab.commandLine.text, layout.col, tab.view.cols, at.row - layout.row, at.col, at.right);
  closeCompletion(tab);
  closeSearch(tab);
  endWalk(tab);
  invoke("session_select_clear", { id: tab.session }).catch((error) => console.warn(error));
  editCommandLine(tab, (line) => line.moveTo(index));
  return true;
}

/** Brings the command line, the indicators and the menu in line with the tab. */
function lineChanged(tab) {
  if (!editsCommandLine(tab)) {
    closeCompletion(tab);
    closeSearch(tab);
    closeInfo(tab);
    tab.walk = null;
  }
  showCommandLine(tab);
  tab.indicators.scl = commandLineIndicator(tab);
  if (tab === tabs.active) {
    indicators.render(tab.indicators);
    syncMenu();
  }
}

// Every tab's line follows the settings. An abbreviation is coloured as the command it becomes
// (SCL-50), so a line may change colour.
store.watch(
  (state) => state.settings,
  () => {
    for (const tab of tabs.tabs) lineChanged(tab);
  },
);
store.watch(
  (state) => state.settings.abbreviations,
  () => {
    for (const tab of tabs.tabs) if (editsCommandLine(tab)) requestHighlight(tab);
  },
);

/** The command-line indicator for `tab` (UI-05): off, a plain terminal, or none. */
function commandLineIndicator(tab) {
  if (!commandLineOn(tab) || tab.line.state === "off") return "off";
  if (tab.line.state === "unavailable") return "unavailable";
  return null;
}

/** Turns the smart command line on or off in `tab`; what it held goes to the shell. */
function setTabCommandLine(tab, on) {
  if (!on && editsCommandLine(tab) && !tab.commandLine.empty) handOff(tab, "");
  tab.commandLineOff = !on;
  syncVim(tab);
  lineChanged(tab);
}

/** Shows the active tab's state in the Shell menu, which acts on the focused window. */
function syncMenu() {
  const tab = tabs.active;
  if (!tab || !windowFocused) return;
  const available = !["unavailable", "off"].includes(tab.line.state);
  invoke("menu_sync_tab", { available, on: !tab.commandLineOff, tabs: tabs.count }).catch(() => {});
}

// Copy mode (§4.7.2): ⌘⇧C, then Vim's keys move a cursor over the scrollback, search it, select
// and copy (VIM-10 – VIM-14). copy-mode.js reads the keys; the session keeps the cursor, the
// selection and the view on their text as output arrives, and its frames show them. Each copy
// mode is numbered, so frames from before it began, or from one already left, don't count.

let copySeq = 0;

/** Starts copy mode in `tab`, even once its shell has exited and the tab stays (TERM-14). */
function enterCopyMode(tab) {
  if (!tab?.session || tab.failed || tab.copy) return;
  closeCompletion(tab);
  closeSearch(tab);
  closeInfo(tab);
  if (findBar.isOpen) findBar.close();
  if (tab === tabs.active) {
    resetScroll();
    clearLink();
  }
  const seq = ++copySeq;
  tab.copy = { seq, keys: new CopyKeys(), status: null, confirmed: false, link: false };
  invoke("session_copy_mode", { id: tab.session, command: { type: "enter", seq } });
  showCopyState(tab);
}

/** Leaves copy mode on the user's behalf, without copying. */
function leaveCopyMode(tab) {
  if (!tab?.copy) return;
  invoke("session_copy_mode", { id: tab.session, command: { type: "leave" } });
  endCopyMode(tab);
  announcer.say("Copy mode off");
}

/** Copy mode is over here: keys go elsewhere from now on, before the session has said so. */
function endCopyMode(tab) {
  const shown = tab.copy?.link;
  tab.copy = null;
  tab.view.setCopy(null);
  showCopyState(tab);
  if (tab === tabs.active) {
    if (shown) clearLink();
    overlays.layout();
    placeInput();
  }
}

/** A key press in copy mode. Characters arrive as text; ⌘ shortcuts go to the menu. */
function copyKeyDown(tab, event, mode) {
  const taker = tab.copy.keys.takes(event, { optionAsMeta: mode.optionAsMeta });
  if (taker !== "copy") return false;
  copyKeys(tab, tab.copy.keys.keydown(event), event.key);
  return true;
}

/**
 * Sends what copy mode's keys made of a key, text or a paste, in order. `key` is the last key,
 * for saying where the cursor went (USA-05).
 */
function copyKeys(tab, { commands, leave }, key = null) {
  for (const command of commands) {
    invoke("session_copy_mode", { id: tab.session, command }).catch((error) => console.warn(error));
  }
  if (commands.length) tab.copy.lastKey = key;
  if (leave) {
    endCopyMode(tab);
    announcer.say(commands.some((command) => command.type === "yank") ? "Copied" : "Copy mode off");
  } else showCopyState(tab);
}

/**
 * Copy mode as `frame` shows it for `tab`, or null. Once the session has shown copy mode, a frame
 * without it means the session ended it, as when the screen it showed went away.
 */
function copyFrame(tab, frame) {
  const copy = tab.copy;
  if (!copy) return null;
  const status = frame.copy;
  if (status?.seq === copy.seq) {
    sayCopyMove(tab, copy.status, status, frame.offset !== tab.view.offset);
    copy.status = status;
    copy.confirmed = true;
    showCopyState(tab);
    return status;
  }
  if (!status && copy.confirmed) {
    endCopyMode(tab);
    announcer.say("Copy mode off");
  }
  return null;
}

/**
 * Says where copy mode's cursor went, from `before` to `status`, once the frame showing it has
 * painted (USA-05): copy mode is how the scrollback is read, a line, word or character at a time.
 */
function sayCopyMove(tab, before, status, scrolled) {
  const key = tab.copy.lastKey;
  tab.copy.lastKey = null;
  const message = status.message && status.message !== before?.message ? status.message : null;
  if (before && !key && !message) return;
  afterPaint(() => {
    const rows = tab.view.rowRuns;
    let text = null;
    if (!before) text = `Copy mode, ${rowText(rows[status.cursor[0]]) || "blank"}`;
    else if (key) text = copyAnnouncement({ key, from: before.cursor, to: status.cursor, scrolled, rows });
    text = [text, message].filter(Boolean).join(". ");
    announcer.say(text);
  });
}

/** Brings the indicator in line with copy mode (UI-05). */
function showCopyState(tab) {
  const copy = tab.copy;
  const state = copy
    ? { visual: copy.status?.visual ?? null, prompt: copy.keys.prompt, message: copy.status?.message ?? null }
    : null;
  if (JSON.stringify(state) === JSON.stringify(tab.indicators.copy)) return;
  tab.indicators.copy = state;
  if (tab === tabs.active) indicators.render(tab.indicators);
}

/**
 * Shows the link `gx` found, underlined, with what it opens beside the cursor; a second `gx` or
 * ↩ opens it (VIM-14, SEC-06).
 */
function showCopyLink(tab) {
  const copy = tab.copy;
  const status = copy?.status;
  if (!copy || copy.link === Boolean(status?.target)) return;
  copy.link = Boolean(status?.target);
  if (!copy.link) {
    clearLink();
    return;
  }
  tab.view.setLink(status.link ?? null);
  const rect = tab.view.cursorElement.getBoundingClientRect();
  showTarget(status.target, null, { x: rect.left, y: rect.top });
  afterPaint(() => announcer.say(`Link: ${linkText(status.target)}`));
}

document.addEventListener("keyup", (event) => {
  if (event.key === COMMAND_KEY) {
    metaDown = false;
    clearLink();
  }
});

// Copy and Select All act on the terminal's selection, or on the find field when it has focus.

function copy() {
  const field = document.activeElement;
  if (field instanceof HTMLInputElement) {
    const text = field.value.slice(field.selectionStart ?? 0, field.selectionEnd ?? 0);
    if (text) invoke("clipboard_write_text", { text });
    return;
  }
  withSession((id) => invoke("session_copy", { id }));
}

function selectAll() {
  const field = document.activeElement;
  if (field instanceof HTMLInputElement) field.select();
  else withSession((id) => invoke("session_select_all", { id }));
}

// Mouse (TERM-09, TERM-03, TERM-11)

/** The last pointer position, for showing a link when ⌘ goes down without a move. */
const pointer = { x: 0, y: 0, inside: false };
/** The button held down over the terminal: reporting to the program, or selecting. */
let drag = null;
let lastMotion = null;
let wheelLines = 0;

function cellFromPoint(x, y) {
  const rect = views.getBoundingClientRect();
  const view = tabs.active?.view;
  const shift = (view?.shift ?? 0) - (view?.pixelScroll ?? 0);
  return cellAt(x - rect.left, y - rect.top, { cell, grid, shift });
}

function pointerCell() {
  return cellFromPoint(pointer.x, pointer.y);
}

const cellKey = (at) => `${at.row}:${at.col}:${at.right}`;

/** Sends a mouse report to the active tab's program. */
function report(action, button, at, event) {
  const tab = tabs.active;
  if (!tab?.session || tab.exited) return;
  const modifiers = { shift: event.shiftKey, alt: event.altKey, ctrl: event.ctrlKey };
  const bytes = encodeMouse({ action, button, row: at.row, col: at.col, ...modifiers }, tab.view.mode);
  if (bytes) invoke("session_report", { id: tab.session, bytes });
}

area.addEventListener("mousedown", (event) => {
  const tab = tabs.active;
  const overlay = Boolean(event.target.closest("#overlay-layer > *, .new-output, .failure"));
  const to = routePress(event, { tab, sclOn: store.settings.smartCommandLine, overlay });
  if (to === "none") return;
  event.preventDefault();
  input.focus();
  closeInfo(tab);
  if (to === "focus") return;
  const at = cellFromPoint(event.clientX, event.clientY);
  if (to === "link") {
    openLinkAt(at);
    return;
  }
  // In copy mode a click moves its cursor, and the program hears nothing.
  if (to === "copy") {
    const command = { type: "move", motion: { type: "cell", row: at.row, col: at.col }, count: 0 };
    copyKeys(tab, { commands: [command], leave: false });
    return;
  }
  if (to === "report") {
    report("press", event.button, at, event);
    drag = { tab, reporting: true, button: event.button, last: cellKey(at) };
    return;
  }
  // On the command line's rows a click puts its cursor there (SCL-60); elsewhere it selects.
  if (to === "line" && placeCursor(tab, at)) return;
  const id = tab.session;
  if (to === "extend") {
    invoke("session_select_extend", { id, row: at.row, col: at.col, right: at.right });
  } else {
    const kind = selectionKind(event.detail, event.altKey);
    invoke("session_select", { id, kind, row: at.row, col: at.col, right: at.right });
  }
  drag = { tab, reporting: false, at, last: cellKey(at), scroll: 0, timer: 0 };
});

document.addEventListener("mousemove", (event) => {
  const rect = views.getBoundingClientRect();
  pointer.x = event.clientX;
  pointer.y = event.clientY;
  pointer.inside =
    event.clientX >= rect.left && event.clientX < rect.right && event.clientY >= rect.top && event.clientY < rect.bottom;
  if (drag) {
    dragTo(cellFromPoint(event.clientX, event.clientY), event);
    return;
  }
  const tab = tabs.active;
  if (!tab?.session || !pointer.inside || event.target.closest?.("#overlay-layer > *")) {
    clearLink();
    return;
  }
  const at = cellFromPoint(event.clientX, event.clientY);
  // ⌘ may have gone down while another window had focus.
  metaDown = commandKey(event);
  if (metaDown) hoverLink(at);
  else clearLink();
  if (!tab.copy && !event.shiftKey && wantsReport("move", tab.view.mode, false) && cellKey(at) !== lastMotion) {
    lastMotion = cellKey(at);
    report("move", BUTTON.NONE, at, event);
  }
});

function dragTo(at, event) {
  if (drag.reporting) {
    if (cellKey(at) !== drag.last && wantsReport("move", drag.tab.view.mode, true)) {
      drag.last = cellKey(at);
      report("move", drag.button, at, event);
    }
    return;
  }
  drag.at = at;
  if (cellKey(at) !== drag.last) {
    drag.last = cellKey(at);
    invoke("session_select_extend", { id: drag.tab.session, row: at.row, col: at.col, right: at.right });
  }
  // Dragging past the top or bottom scrolls and keeps selecting.
  dragScroll(at.above ? 1 : at.below ? -1 : 0);
}

function dragScroll(direction) {
  if (direction === drag.scroll) return;
  clearInterval(drag.timer);
  drag.scroll = direction;
  if (!direction) return;
  const current = drag;
  current.timer = setInterval(() => {
    const id = current.tab.session;
    const row = direction > 0 ? 0 : grid.rows - 1;
    invoke("session_scroll", { id, delta: direction });
    invoke("session_select_extend", { id, row, col: current.at.col, right: current.at.right });
  }, 50);
}

document.addEventListener("mouseup", (event) => {
  if (!drag) return;
  if (drag.reporting) report("release", drag.button, cellFromPoint(event.clientX, event.clientY), event);
  clearInterval(drag.timer);
  drag = null;
});

area.addEventListener("contextmenu", (event) => event.preventDefault());

area.addEventListener(
  "wheel",
  (event) => {
    const tab = tabs.active;
    const to = routeWheel(event, { tab, motion: motionLevel() });
    if (to === "none") return;
    event.preventDefault();
    perf.busy("scroll");
    if (to === "smooth") {
      smoothScroll(tab, -event.deltaY / cell.height);
      return;
    }
    if (scroll.active) resetScroll();
    wheelLines += event.deltaMode === WheelEvent.DOM_DELTA_LINE ? event.deltaY : event.deltaY / cell.height;
    const lines = Math.trunc(wheelLines);
    if (lines === 0) return;
    wheelLines -= lines;
    if (to === "report") {
      const at = cellFromPoint(event.clientX, event.clientY);
      const button = lines < 0 ? BUTTON.WHEEL_UP : BUTTON.WHEEL_DOWN;
      for (let i = 0; i < Math.abs(lines); i++) report("wheel", button, at, event);
    } else if (to === "arrows") {
      // Full-screen programs such as less scroll with arrow keys.
      const key = lines < 0 ? "ArrowUp" : "ArrowDown";
      send(encodeKey({ key, code: key }, programKeys(tab)).repeat(Math.abs(lines)));
    } else {
      invoke("session_scroll", { id: tab.session, delta: -lines });
    }
  },
  { passive: false },
);

// Smooth scrolling (ANI-01): under full motion the scrollback follows the trackpad pixel by
// pixel, and comes to rest on a whole line once the fingers stop. Programs that take the wheel,
// and reduced or no motion, scroll by whole lines as above.

const scroll = new ScrollTracker();
/** How long after the last wheel event a scroll counts as ended, momentum included. */
const SETTLE_AFTER_MS = 120;
let settleTimer = 0;
/** The view easing onto a whole line, while it does. */
let settling = null;

const edges = (view) => ({ canUp: view.canUp, canDown: view.canDown });

function drawScroll(tab) {
  tab.view.setPixelScroll(scroll.offset(edges(tab.view)));
}

function sendScroll(tab, request) {
  if (request) invoke("session_scroll", { id: tab.session, delta: request.lines, seq: request.seq });
}

function smoothScroll(tab, lines) {
  clearTimeout(settleTimer);
  if (settling) {
    // Carry on from where the view is drawn, mid-ease (ANI-04).
    scroll.resumeFrom(tab.view.drawnPixelScroll(cell.height));
    stopSettling();
  }
  sendScroll(tab, scroll.wheel(lines));
  drawScroll(tab);
  settleTimer = setTimeout(() => settle(tab), SETTLE_AFTER_MS);
}

/** Eases the view onto the nearest whole line, then hands that line to the session. */
function settle(tab) {
  if (tab !== tabs.active || !scroll.active) return;
  // A scroll still on its way could arrive mid-ease; wait for it.
  if (scroll.pending() !== 0) {
    settleTimer = setTimeout(() => settle(tab), 20);
    return;
  }
  const from = tab.view.pixelScroll;
  scroll.settle(edges(tab.view));
  drawScroll(tab);
  const easing = tab.view.settle(from);
  if (!easing) {
    land(tab);
    return;
  }
  settling = tab.view;
  whenFinished(easing, () => land(tab));
}

function land(tab) {
  stopSettling();
  if (tab !== tabs.active) return;
  sendScroll(tab, scroll.land());
  drawScroll(tab);
}

function stopSettling() {
  settling?.stopSettling();
  settling = null;
}

/** Brings the scroll in progress up to date with a frame of the active tab. */
function followScroll(tab, frame) {
  if (!scroll.active) return;
  if (tab.view.mode & MODE.ALT_SCREEN) {
    resetScroll();
    return;
  }
  scroll.ack(frame.scrollSeq);
  drawScroll(tab);
}

/** Drops the scroll in progress and draws the view where its frame puts it. */
function resetScroll() {
  clearTimeout(settleTimer);
  stopSettling();
  scroll.reset();
  tabs.active?.view.setPixelScroll(0);
}

// Links (TERM-11, SEC-06): with ⌘ held, the link under the pointer is underlined and its real
// target shown; ⌘-click opens it, only once it has been shown.

const hover = { key: null, link: null, pending: false, next: null };

function spanContains([startRow, startCol, endRow, endCol], { row, col }) {
  if (row < startRow || row > endRow) return false;
  if (row === startRow && col < startCol) return false;
  return !(row === endRow && col > endCol);
}

function hoverLink(at) {
  if (hover.link?.span && spanContains(hover.link.span, at)) return;
  const key = `${at.row}:${at.col}`;
  if (key === hover.key) return;
  hover.key = key;
  if (hover.pending) hover.next = at;
  else lookUpLink(at);
}

async function lookUpLink(at) {
  const tab = tabs.active;
  if (!tab?.session) return;
  hover.pending = true;
  const link = await invoke("session_link_at", { id: tab.session, row: at.row, col: at.col }).catch(() => null);
  hover.pending = false;
  if (hover.next) {
    const next = hover.next;
    hover.next = null;
    lookUpLink(next);
    return;
  }
  if (!metaDown || tab !== tabs.active) return;
  showLink(tab, link);
}

function showLink(tab, link) {
  hover.link = link;
  tab.view.setLink(link?.span ?? null);
  area.classList.toggle("over-link", Boolean(link));
  if (!link) {
    linkTarget.hidden = true;
    return;
  }
  showTarget(link.target, link.refused ?? (link.reveals ? (MAC ? "⌘-click shows it in the Finder" : "Ctrl-click shows it in its folder") : null));
}

/**
 * Shows a link's real target in the bubble, beside `at`, and below it `note`: what opening it
 * does, or why it doesn't open (SEC-06). Characters a reader couldn't see are named, and only
 * the middle of a long target is left out.
 */
function showTarget(target, note, at = pointer) {
  const label = document.createElement("div");
  label.className = "link-label";
  for (const part of linkLabel(target)) {
    if (part.text !== undefined) {
      label.append(part.text);
      continue;
    }
    const mark = document.createElement("span");
    mark.className = part.hidden ? "link-hidden" : "link-elided";
    mark.textContent = part.hidden ?? "…";
    label.append(mark);
  }
  const parts = [label];
  if (note) {
    const said = document.createElement("div");
    said.className = "link-note";
    said.textContent = note;
    parts.push(said);
  }
  linkTarget.replaceChildren(...parts);
  placeTooltip(at);
}

/** Shows `text`, such as why a link didn't open, in the link bubble. */
function showTooltip(text, at = pointer) {
  linkTarget.textContent = text;
  placeTooltip(at);
}

/** Puts the link bubble beside `at`: the pointer, or copy mode's cursor. */
function placeTooltip(at) {
  linkTarget.hidden = false;
  const areaRect = area.getBoundingClientRect();
  const width = linkTarget.offsetWidth;
  const height = linkTarget.offsetHeight;
  let left = at.x - areaRect.left + 12;
  let top = at.y - areaRect.top + 18;
  if (left + width > areaRect.width - 4) left = Math.max(4, areaRect.width - width - 4);
  if (top + height > areaRect.height - 4) top = at.y - areaRect.top - height - 8;
  linkTarget.style.left = `${left}px`;
  linkTarget.style.top = `${Math.max(4, top)}px`;
}

function clearLink() {
  hover.key = null;
  hover.next = null;
  if (!hover.link && linkTarget.hidden) return;
  hover.link = null;
  tabs.active?.view.setLink(null);
  area.classList.remove("over-link");
  linkTarget.hidden = true;
}

function openLinkAt(at) {
  const tab = tabs.active;
  const link = hover.link;
  if (!link?.span || !spanContains(link.span, at)) {
    // Not shown yet: show it first (SEC-06).
    hoverLink(at);
    return;
  }
  // Its bubble says why it doesn't open.
  if (link.refused) return;
  // Only the target shown opens. One that changed since is shown instead.
  invoke("session_open_link", { id: tab.session, row: at.row, col: at.col, shown: link.target })
    .then((changed) => {
      if (changed && metaDown && tab === tabs.active) showLink(tab, changed);
    })
    .catch((error) => showTooltip(String(error)));
}

function setWindowFocused(focused) {
  windowFocused = focused;
  document.body.classList.toggle("window-focused", focused);
  if (!focused) {
    optionDown.AltLeft = optionDown.AltRight = false;
    metaDown = false;
    clearLink();
  }
  reportFocus(tabs.active, focused);
  if (focused) syncMenu();
}
window.addEventListener("focus", () => setWindowFocused(true));
window.addEventListener("blur", () => setWindowFocused(false));
setWindowFocused(windowFocused);

for (const dialog of [shortcutsDialog, tourDialog, confirmElement, chooseShellElement]) {
  dialog.addEventListener("close", () => focusTerminal());
}

// Actions

const runAction = createActionRouter({
  "new-tab": () => openTab({ cwdFrom: tabs.active?.session ?? null }),
  "new-private-tab": () => openTab({ cwdFrom: tabs.active?.session ?? null, private: true }),
  "new-window": () => invoke("window_open", { cwdFrom: tabs.active?.session ?? null }),
  "close-tab": () => tabs.active && requestCloseTab(tabs.activeId),
  "close-window": () => closeWindow(),
  "prev-tab": () => cycleTab(-1),
  "next-tab": () => cycleTab(1),
  "show-prev-tab": () => cycleTab(-1),
  "show-next-tab": () => cycleTab(1),
  "move-tab-to-new-window": () => {
    if (tabs.count > 1) moveTabs([tabs.active], { kind: "newWindow", drop: null, grab: null });
  },
  selectTab: (index) => tabs.tabs.at(index) && activate(tabs.tabs.at(index).id),
  "move-tab-left": () => tabs.active && moveTab(tabs.activeId, tabs.indexOf(tabs.activeId) - 1),
  "move-tab-right": () => tabs.active && moveTab(tabs.activeId, tabs.indexOf(tabs.activeId) + 1),
  // In copy mode, keys don't edit the command line, and nothing is undone.
  undo: () => !tabs.active?.copy && undo(tabs.active),
  redo: () => !tabs.active?.copy && undo(tabs.active, true),
  copy: () => copy(),
  paste: () => pasteFromClipboard(),
  "select-all": () => {
    leaveCopyMode(tabs.active);
    selectAll();
  },
  "copy-mode": () => (tabs.active?.copy ? leaveCopyMode(tabs.active) : enterCopyMode(tabs.active)),
  find: () => {
    leaveCopyMode(tabs.active);
    findBar.open();
  },
  "find-next": () => findBar.step(false),
  "find-previous": () => findBar.step(true),
  // The scrollback from the keyboard (USA-01). Copy mode keeps its own view.
  "scroll-to-top": () => scrollView({ to: "top" }),
  "scroll-to-bottom": () => scrollView({ to: "bottom" }),
  "page-up": () => scrollView({ to: "page-up" }),
  "page-down": () => scrollView({ to: "page-down" }),
  "line-up": () => scrollView({ delta: 1 }),
  "line-down": () => scrollView({ delta: -1 }),
  "zoom-in": () => zoom("zoom-in"),
  "zoom-out": () => zoom("zoom-out"),
  "zoom-reset": () => zoom("zoom-reset"),
  "smart-command-line-tab": () => tabs.active && setTabCommandLine(tabs.active, tabs.active.commandLineOff),
  "clear-history": () => clearHistory(),
  "keyboard-shortcuts": () => openShortcutsSheet(shortcutsDialog, store.keymap),
  "welcome-tour": () => openDialog(tourDialog),
});

listenHere("menu-action", (event) => {
  splash?.dismiss();
  runAction(event.payload);
});
// The settings, the appearance, the shortcuts and the keyboard layout, as they change anywhere.
store.connect(listenAll);

// Invalid settings (SET-03): every window names them until they are fixed or dismissed.
const settingsNotice = new SettingsNotice(document.getElementById("settings-notice"), {
  openSettings: (section) => invoke("settings_open", { section }).catch((error) => console.warn(error)),
  openFile: () => invoke("settings_open_file").catch((error) => console.warn(error)),
  dismiss: () => invoke("settings_dismiss_problems").catch((error) => console.warn(error)),
});
settingsNotice.show(init.settingsProblems);
listenAll("settings-problems", (event) => settingsNotice.show(event.payload));
// A command ran, or was deleted, anywhere: open searches show the history as it now is (SCL-40).
listenAll("history-changed", () => {
  for (const tab of tabs.tabs) if (tab.search) requestSearch(tab);
});
// The window is set up: from here on, keys go where input.js says.
started = true;

// Start: the tabs of this window from the last quit (TERM-18), or one tab (TERM-01).

const restore = init.restore ?? { tabs: [null], active: 0 };
if (restore.adopt?.length) {
  // A window opened for tabs moved from another (USA-02).
  adoptTabs(restore.adopt, { activate: true });
} else {
  for (const cwd of restore.tabs) openTab({ cwd });
  const first = tabs.tabs[restore.active];
  if (first) activate(first.id);
}

if (splash) splashTab = tabs.active;

// A chosen family without a bold face gets bold that keeps the grid (FNT-11).
checkBoldFace();

// Typed before this script ran: the focused input kept it.
if (typedText()) {
  splash?.dismiss();
  flushInput();
} else rest();

// The tour comes after the splash screen (UI-07), then the offer to import the shell's history
// (SCL-46).
const welcomed = Promise.all([firstFrame, splash?.closed]);
const toured = init.tourPending
  ? welcomed.then(() => openDialog(tourDialog)).then(() => invoke("tour_mark_seen"))
  : welcomed;
toured.then(() => offerImport()).catch((error) => console.warn(error));
