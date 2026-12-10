// What the launched tests share (tests/perf/measure.mjs, tests/screenshots/capture.mjs): a
// fresh home for each launch, launching the release build in it, reading what it records with
// TWOMINAL_PERF, and finding, showing, hiding and typing into its window.
//
// Needs only Node's standard library and macOS's own tools. The window and the keys go through
// JavaScript for Automation (osascript), which reaches CoreGraphics and AppKit.

import { execFileSync, spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

export const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
/** Where `cargo tauri build --no-bundle` puts the app. */
export const releaseBinary = path.join(root, "src-tauri/target/release/twominal");
/** The bundle identifier in tauri.conf.json, which names the app's data folder. */
export const IDENTIFIER = "com.two.twominal";

export const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** This macOS's version, such as `27.2.1 (26B131)`. */
export function macosVersion() {
  const read = (key) => execFileSync("/usr/bin/sw_vers", [key], { encoding: "utf8" }).trim();
  return `${read("-productVersion")} (${read("-buildVersion")})`;
}

/** Builds the release app, as `releaseBinary`. */
export function buildRelease() {
  execFileSync("cargo", ["tauri", "build", "--no-bundle"], { cwd: root, stdio: "inherit" });
}

/**
 * A home for one launch: settings with the splash on or off and zsh as the shell, unless
 * `settings` gives the whole file; the tour and the history import already dealt with; `tabs`
 * tabs in one window, at `frame` (logical points, as state.json keeps it) if given; and zsh
 * startup files that are empty but for `zshrc`. `files` adds more, by path from the home, such
 * as `data/history.jsonl` for the app's data folder, which is named after the app's
 * `identifier`. The home is made in `parent`.
 */
export function freshHome({
  splash = false,
  tabs = 1,
  zshrc = "",
  settings,
  frame,
  state = {},
  files = {},
  prefix = "twominal-perf-",
  parent = os.tmpdir(),
  identifier = IDENTIFIER,
} = {}) {
  const home = fs.mkdtempSync(path.join(parent, prefix));
  const config = path.join(home, ".config/twominal");
  fs.mkdirSync(config, { recursive: true });
  fs.writeFileSync(
    path.join(config, "settings.toml"),
    settings ?? `[general]\nshow-splash = ${splash}\n\n[shell]\npath = "/bin/zsh"\n`,
  );
  const data = path.join(home, "Library/Application Support", identifier);
  fs.mkdirSync(data, { recursive: true });
  const window = { tabs: Array(tabs).fill(home), active: 0, ...(frame && { frame }) };
  const windows = tabs > 1 || frame ? [window] : [];
  fs.writeFileSync(
    path.join(data, "state.json"),
    JSON.stringify({ tourVersionSeen: 1, historyImportOffered: true, windows, ...state }),
  );
  const zdot = path.join(home, "zdot");
  fs.mkdirSync(zdot);
  for (const file of [".zshenv", ".zprofile", ".zlogin"]) fs.writeFileSync(path.join(zdot, file), "");
  fs.writeFileSync(path.join(zdot, ".zshrc"), zshrc);
  for (const [name, content] of Object.entries(files)) {
    const file = name.startsWith("data/") ? path.join(data, name.slice(5)) : path.join(home, name);
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, content, { mode: 0o600 });
  }
  return { home, zdot, config, data, log: path.join(home, "perf.jsonl") };
}

/** Deletes a home `freshHome` made. */
export function removeHome({ home }) {
  fs.rmSync(home, { recursive: true, force: true });
}

/**
 * The name of the data folder `binary` keeps its state and history in: its bundle identifier,
 * which a build may have been given in place of tauri.conf.json's. Found by launching it in a
 * throwaway home, where it writes its shell integration scripts there at once.
 */
export async function dataFolderName(binary) {
  const probe = freshHome({ prefix: "twominal-probe-" });
  const support = path.dirname(probe.data);
  fs.rmSync(probe.data, { recursive: true });
  const app = launch(binary, probe, { record: false });
  try {
    const until = Date.now() + 15_000;
    while (Date.now() < until) {
      const names = fs.readdirSync(support);
      const found = names.find((name) => fs.existsSync(path.join(support, name, "shell-integration")));
      if (found) return found;
      if (app.child.exitCode !== null) throw new Error(`the app exited: ${app.errors}`);
      await sleep(50);
    }
    throw new Error("the app wrote no shell integration scripts, so its data folder is unknown");
  } finally {
    await app.stop();
    removeHome(probe);
  }
}

/**
 * Launches `binary` in `home`, recording measurements unless `record` is false. Its environment
 * is `env`, by default this process's own, with the home's in place of the user's.
 */
export function launch(binary, { home, zdot, log }, { record = true, env: base = process.env } = {}) {
  const env = {
    ...base,
    HOME: home,
    XDG_CONFIG_HOME: path.join(home, ".config"),
    ZDOTDIR: zdot,
  };
  delete env.TWOMINAL_PERF;
  if (record) env.TWOMINAL_PERF = log;
  const launched = Date.now();
  const child = spawn(binary, [], { env, stdio: ["ignore", "ignore", "pipe"] });
  let errors = "";
  child.stderr.on("data", (data) => (errors += data));
  const exited = new Promise((resolve) => child.on("exit", resolve));
  return {
    child,
    launched,
    get errors() {
      return errors;
    },
    async stop() {
      child.kill("SIGTERM");
      await Promise.race([exited, sleep(3000)]);
      if (child.exitCode === null) child.kill("SIGKILL");
    },
  };
}

/** The log's entries so far. */
export function entries(log) {
  if (!fs.existsSync(log)) return [];
  return fs
    .readFileSync(log, "utf8")
    .split("\n")
    .filter(Boolean)
    .flatMap((line) => {
      try {
        return [JSON.parse(line)];
      } catch {
        return [];
      }
    });
}

/** Waits for an entry that `matches`, at most `limit` ms. */
export async function waitFor(log, matches, limit, app) {
  const until = Date.now() + limit;
  while (Date.now() < until) {
    const found = entries(log).find(matches);
    if (found) return found;
    if (app?.child.exitCode !== null && app?.child.exitCode !== undefined) {
      throw new Error(`the app exited: ${app.errors}`);
    }
    await sleep(25);
  }
  throw new Error(`timed out waiting in ${log}`);
}

export const mark = (name) => (entry) => entry.kind === "mark" && entry.name === name;

// Watches for a window of the process whose pid `pidFile` will hold to come on screen, and
// prints when, in ms since the epoch. Run by osascript, so it needs no permission.
export const WINDOW_SHOWN = `
ObjC.import("CoreGraphics");
ObjC.import("Foundation");
function run(argv) {
  // A process's first question to the window server costs the window server a while, slowing
  // the launch by some 30 ms: asked now, before the launch, it slows nothing being measured.
  $.CGWindowListCopyWindowInfo($.kCGWindowListOptionOnScreenOnly, 0);
  const until = Date.now() + 10000;
  let pid = 0;
  while (Date.now() < until) {
    if (!pid) {
      const text = $.NSString.stringWithContentsOfFileEncodingError(argv[0], $.NSUTF8StringEncoding, null);
      pid = text.isNil() ? 0 : Number(text.js);
      if (!pid) {
        delay(0.002);
        continue;
      }
    }
    const windows = ObjC.castRefToObject($.CGWindowListCopyWindowInfo($.kCGWindowListOptionOnScreenOnly, 0));
    for (let i = 0; i < windows.count; i++) {
      const window = windows.objectAtIndex(i);
      const owner = ObjC.unwrap(window.objectForKey("kCGWindowOwnerPID"));
      const layer = ObjC.unwrap(window.objectForKey("kCGWindowLayer"));
      if (owner === pid && layer === 0) return String(Date.now());
    }
    // Asking the window server without a pause would slow the window it waits for.
    delay(0.002);
  }
  return "";
}`;

/** Starts watching for the window of the app about to launch; `launched(app)` names it. */
export async function watchWindow() {
  const pidFile = path.join(fs.mkdtempSync(path.join(os.tmpdir(), "twominal-window-")), "pid");
  const shown = new Promise((resolve) => {
    const watcher = spawn("/usr/bin/osascript", ["-l", "JavaScript", "-e", WINDOW_SHOWN, pidFile]);
    let out = "";
    watcher.stdout.on("data", (data) => (out += data));
    watcher.on("exit", () => resolve(Number(out.trim()) || null));
  });
  // osascript takes a moment to start; the window mustn't come before it looks.
  await sleep(700);
  return {
    launched: (app) => fs.writeFileSync(pidFile, String(app.child.pid)),
    shown,
  };
}

/** Hides the app as ⌘H would; whether it could. Needs permission to script System Events. */
export function hideApp(pid) {
  try {
    execFileSync(
      "/usr/bin/osascript",
      ["-e", `tell application "System Events" to set visible of (first process whose unix id is ${pid}) to false`],
      { stdio: "ignore", timeout: 10_000 },
    );
    return true;
  } catch {
    return false;
  }
}

/** Runs `script`, JavaScript for Automation, with `args`; what it returns, as text. */
export function jxa(script, args = [], { timeout = 20_000 } = {}) {
  // After `--`, an argument such as a negative coordinate isn't taken for an option.
  return execFileSync("/usr/bin/osascript", ["-l", "JavaScript", "-e", script, "--", ...args.map(String)], {
    encoding: "utf8",
    timeout,
  }).trim();
}

// The largest on-screen window of the process `argv[0]` in the normal layer: its number and its
// bounds, in points from the top left of the main display. Needs no permission.
const APP_WINDOW = `
ObjC.import("CoreGraphics");
ObjC.import("Foundation");
function run(argv) {
  const pid = Number(argv[0]);
  const all = ObjC.deepUnwrap(ObjC.castRefToObject(
    $.CGWindowListCopyWindowInfo($.kCGWindowListOptionOnScreenOnly | $.kCGWindowListExcludeDesktopElements, 0)));
  const mine = all.filter((w) => w.kCGWindowOwnerPID === pid && w.kCGWindowLayer === 0);
  mine.sort((a, b) => b.kCGWindowBounds.Width * b.kCGWindowBounds.Height - a.kCGWindowBounds.Width * a.kCGWindowBounds.Height);
  if (!mine.length) return "";
  const { X, Y, Width, Height } = mine[0].kCGWindowBounds;
  return JSON.stringify({ id: mine[0].kCGWindowNumber, x: X, y: Y, width: Width, height: Height });
}`;

/** The app's window on screen, `{id, x, y, width, height}` in points, or null. */
export function appWindow(pid) {
  const out = jxa(APP_WINDOW, [pid]);
  return out ? JSON.parse(out) : null;
}

/** Waits for the app's window to come on screen, at most `limit` ms. */
export async function waitForWindow(app, limit = 10_000) {
  const until = Date.now() + limit;
  while (Date.now() < until) {
    const window = appWindow(app.child.pid);
    if (window) return window;
    if (app.child.exitCode !== null) throw new Error(`the app exited: ${app.errors}`);
    await sleep(100);
  }
  throw new Error("the window never came on screen");
}

const POINTER_OVER = `
ObjC.import("AppKit");
function run(argv) {
  const [x, y, width, height] = argv.map(Number);
  const pointer = $.NSEvent.mouseLocation;
  // AppKit counts up from the main display's bottom; window bounds, down from its top.
  const top = $.NSScreen.screens.objectAtIndex(0).frame.size.height - pointer.y;
  return String(pointer.x >= x && pointer.x < x + width && top >= y && top < y + height);
}`;

/** Whether the mouse pointer is over `window` (`appWindow`'s bounds), where it may show hovers. */
export function pointerOver({ x, y, width, height }) {
  return jxa(POINTER_OVER, [x, y, width, height]) === "true";
}

const FRONTMOST = `
ObjC.import("AppKit");
function run() {
  const app = $.NSWorkspace.sharedWorkspace.frontmostApplication;
  return app.isNil() ? "0" : String(app.processIdentifier);
}`;

/** The pid of the app in front, which keys go to. */
export function frontmost() {
  return Number(jxa(FRONTMOST));
}

// Brings the app `argv[0]` to the front, as clicking its window would, and waits a moment for it
// to get there; only that app, and no setting changes. Through System Events, since macOS turns
// down NSRunningApplication's activate from a process in the background (cooperative
// activation); that is tried too, should scripting System Events not be allowed.
const ACTIVATE = `
ObjC.import("AppKit");
function run(argv) {
  const pid = Number(argv[0]);
  const front = () => $.NSWorkspace.sharedWorkspace.frontmostApplication.processIdentifier === pid;
  const app = $.NSRunningApplication.runningApplicationWithProcessIdentifier(pid);
  if (app.isNil()) return "gone";
  try {
    Application("System Events").processes.whose({ unixId: pid })[0].frontmost = true;
  } catch (error) {
    app.activateWithOptions($.NSApplicationActivateIgnoringOtherApps);
  }
  for (let i = 0; i < 40; i++) {
    if (front()) return "front";
    delay(0.05);
  }
  return "behind";
}`;

/** Brings the app with `pid` to the front; whether it got there. */
export function activate(pid) {
  return frontmost() === pid || jxa(ACTIVATE, [pid]) === "front";
}

// Posts keys to the process `argv[0]` alone, never to whatever app is in front: CoreGraphics
// events addressed to its pid, which it takes even in the background. `argv[1]` is JSON, a list
// of `{text}` to type, or `{code, flags}` for one key by its virtual key code, with CGEventFlags.
// Refuses unless that process is in front all along, since a window in the background looks and
// acts otherwise: a hollow cursor, and menus that close. Needs the permission to post events
// (Privacy & Security ▸ Accessibility).
const POST_KEYS = `
ObjC.import("CoreGraphics");
ObjC.import("AppKit");
ObjC.bindFunction("CGEventKeyboardSetUnicodeString", ["void", ["void *", "unsigned long", "void *"]]);
function run(argv) {
  const pid = Number(argv[0]);
  const keys = JSON.parse(argv[1]);
  const front = () => $.NSWorkspace.sharedWorkspace.frontmostApplication.processIdentifier === pid;
  if (!front()) return "behind";
  const post = (code, flags, text) => {
    for (const down of [true, false]) {
      const event = $.CGEventCreateKeyboardEvent($(), code, down);
      $.CGEventSetFlags(event, flags);
      if (text !== null) {
        const utf16 = $(text).dataUsingEncoding($.NSUTF16LittleEndianStringEncoding);
        $.CGEventKeyboardSetUnicodeString(event, utf16.length / 2, utf16.bytes);
      }
      $.CGEventPostToPid(pid, event);
      delay(0.008);
    }
  };
  for (const key of keys) {
    if (key.text !== undefined) {
      for (const char of key.text) post(0, 0, char);
    } else {
      post(key.code, key.flags ?? 0, null);
    }
    delay(0.02);
  }
  return front() ? "ok" : "behind";
}`;

/** Virtual key codes and flags for `postKeys`. */
export const KEY = {
  return: { code: 36 },
  tab: { code: 48 },
  escape: { code: 53 },
  ctrlC: { code: 8, flags: 0x40000 },
};

/**
 * Types `keys` into the app with `pid` and nowhere else: a list of strings, typed as they are,
 * and `KEY` entries. Brings the app to the front first if it isn't; throws if it can't, or if
 * another app came to the front while the keys were posted.
 */
export function postKeys(pid, keys) {
  if (!activate(pid)) throw new Error("Twominal couldn't be brought to the front, so nothing was typed");
  const list = keys.map((key) => (typeof key === "string" ? { text: key } : key));
  const outcome = jxa(POST_KEYS, [pid, JSON.stringify(list)], { timeout: 60_000 });
  if (outcome !== "ok") {
    throw new Error("another app came to the front while keys were typed into Twominal (they went to Twominal alone)");
  }
}
