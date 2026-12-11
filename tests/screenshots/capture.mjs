#!/usr/bin/env node
// Screenshots of the release build in both themes, compared with reference images (ARC-08), and
// the plain terminal of AT-18:
//
//   dark-sample, light-sample   colours, attributes, ligatures, box drawing, and a typed command
//                               line with its highlighting and a suggestion, in Vim's Insert
//                               mode as by default
//   dark-menu, light-menu       the completion menu, for `twdemo-` and Tab
//   plain                       the splash, animation, smart command line and Vim mode all off:
//                               a command's output, ⌃C stopping `sleep 30`, and the screen
//   dark-splash, light-splash   the splash screen at launch, held by a shell slow to start; it
//                               shows the version, so a new version needs --update
//
//   node tests/screenshots/capture.mjs [--no-build] [--binary PATH] [--update]
//                                      [--tolerance PERCENT] [case ...]
//
// Each case launches the app in a fresh home of its own, with known settings, shell startup
// files, history and window frame, types into it, and captures its window until two captures in
// a row are the same. The capture, converted to sRGB, is compared with
// tests/screenshots/<case>@<scale>x.png: a pixel differs when a channel is off by more than 16,
// and at most --tolerance percent of them (0.05 by default) may. A failed case leaves its capture
// and a diff in tests/screenshots/out/. --update writes the references instead. Either way the
// terminal's background is checked against the theme's --term-bg.
//
// Keys go to Twominal alone, as CoreGraphics events addressed to its process, never to the app
// in front. Twominal comes to the front as it launches, and is kept there while it is typed into
// and captured, since a window in the background looks otherwise; should another app take the
// front, System Events brings Twominal back. Needs Screen Recording and Accessibility permission
// for the app this runs from, Increase Contrast off, and only Node's standard library and
// macOS's own tools.

import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

import {
  activate,
  appWindow,
  buildRelease,
  dataFolderName,
  freshHome,
  IDENTIFIER,
  frontmost,
  jxa,
  KEY,
  launch,
  macosVersion,
  mark,
  pointerOver,
  postKeys,
  releaseBinary,
  removeHome,
  root,
  sleep,
  waitFor,
  waitForWindow,
} from "../harness.mjs";
import { MOTION } from "../../src/js/motion.js";
import { SPLASH } from "../../src/js/splash.js";
import { compare, decode, encode, equal } from "./png.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const SRGB = "/System/Library/ColorSync/Profiles/sRGB Profile.icc";
/** A pixel differs when any channel is off by more than this. */
export const CHANNEL = 16;
/** The percentage of pixels that may differ, unless --tolerance says otherwise. */
export const TOLERANCE = 0.05;
/** The window's place and inner size, in points, as state.json keeps it. */
export const FRAME = { x: 80, y: 80, width: 800, height: 560 };
/** Where the terminal's background is checked: points in from the window's bottom right. */
export const BACKGROUND_AT = { right: 40, bottom: 120 };
/** How far each channel of that pixel may be from --term-bg, for rounding in the conversion. */
const BACKGROUND_SLACK = 3;
/** How many captures a case may take to find two in a row the same. */
const CAPTURES = 10;

/** The command line typed in the sample cases, and the history entry it should suggest. */
const SAMPLE_LINE = 'ls -la "$HOME" | grep -v x && git st';
const SUGGESTED = 'ls -la "$HOME" | grep -v x && git status --short';

export const CASES = {
  "dark-sample": { theme: "dark", drive: typeLine },
  "light-sample": { theme: "light", drive: typeLine },
  "dark-menu": { theme: "dark", drive: openMenu },
  "light-menu": { theme: "light", drive: openMenu },
  plain: { theme: "dark", plain: true, drive: plainTerminal },
  "dark-splash": { theme: "dark", splash: true },
  "light-splash": { theme: "light", splash: true },
};

const USAGE = `usage: node tests/screenshots/capture.mjs [--no-build] [--binary PATH] [--update] [--tolerance PERCENT] [case ...]
cases: ${Object.keys(CASES).join(", ")}`;

/** The command line's options; throws, saying why, for one it doesn't know. */
export function parseArgs(argv) {
  const options = { build: true, binary: null, update: false, tolerance: TOLERANCE, cases: [], help: false };
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === "--no-build") options.build = false;
    else if (arg === "--update") options.update = true;
    else if (arg === "--help" || arg === "-h") options.help = true;
    else if (arg === "--binary" || arg === "--tolerance") {
      const value = argv[++i];
      if (value === undefined || value.startsWith("--")) throw new Error(`${arg} needs a value`);
      if (arg === "--binary") options.binary = value;
      else {
        const percent = Number(value);
        if (value.trim() === "" || !(percent >= 0 && percent <= 100)) {
          throw new Error(`--tolerance takes a percentage from 0 to 100, not "${value}"`);
        }
        options.tolerance = percent;
      }
    } else if (arg.startsWith("-")) throw new Error(`no option ${arg}\n${USAGE}`);
    else if (!Object.hasOwn(CASES, arg)) throw new Error(`no case "${arg}"\n${USAGE}`);
    else if (!options.cases.includes(arg)) options.cases.push(arg);
  }
  // Another build, such as an older one to compare with, isn't built.
  if (options.binary) options.build = false;
  if (!options.cases.length) options.cases = Object.keys(CASES);
  return options;
}

/**
 * The Dark and Light themes' colours by token, such as `term-bg`, as `#rrggbb`, from the Rust
 * source that holds them (styles.css names the tokens; their values live in theme.rs).
 */
export function themeColors(source) {
  const themes = {};
  for (const [name, constant] of [
    ["dark", "DARK"],
    ["light", "LIGHT"],
  ]) {
    const start = source.search(new RegExp(`const ${constant}\\s*:[^=]*=\\s*&\\[`));
    if (start < 0) throw new Error(`no ${constant} theme in the source`);
    const block = source.slice(start, source.indexOf("];", start));
    const colors = {};
    for (const [, token, hex] of block.matchAll(/\("([a-z0-9-]+)",\s*rgba?\(0x([0-9a-fA-F]{6}(?:[0-9a-fA-F]{2})?)\)\)/g)) {
      colors[token] = `#${hex.toLowerCase()}`;
    }
    if (!colors["term-bg"]) throw new Error(`no term-bg in the ${constant} theme`);
    themes[name] = colors;
  }
  return themes;
}

/** `#rrggbb` as `[r, g, b]`. */
export function rgb(hex) {
  const match = /^#([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})/i.exec(hex);
  if (!match) throw new Error(`not a colour: ${hex}`);
  return match.slice(1, 4).map((part) => parseInt(part, 16));
}

/** The source file with the themes' colours, wherever in src-tauri/src it is. */
export function themeSource() {
  const dir = path.join(root, "src-tauri/src");
  for (const file of fs.readdirSync(dir, { recursive: true })) {
    if (path.basename(file) !== "theme.rs") continue;
    const text = fs.readFileSync(path.join(dir, file), "utf8");
    if (/const DARK\s*:/.test(text)) return text;
  }
  throw new Error("can't find the themes' colours (theme.rs) in src-tauri/src");
}

/** The reference image's file name for a case at a display scale. */
export const referenceName = (name, scale) => `${name}@${scale}x.png`;

/** settings.toml for a case. */
export function settingsFor({ theme, plain = false, splash = false }) {
  let text = `[general]
show-splash = ${splash}
always-show-tab-bar = true

[appearance]
theme = "${theme}"
animations = "off"

[text]
font-family = "Cascadia Code"
font-size = 13
line-height = 1.2

[shell]
path = "/bin/zsh"
`;
  // AT-18: with the splash and animation already off, the smart command line and Vim mode too.
  if (plain) text += "\n[command-line]\nenabled = false\n\n[vim]\nenabled = false\n";
  return text;
}

const ZSHRC = `# A known prompt and cursor, and names for the completion menu (tests/screenshots).
PROMPT='%# '
RPROMPT=''
alias twdemo-alias='print -r -- alias'
twdemo-hello() { print -r -- hello }
twdemo-world() { print -r -- world }
source "$ZDOTDIR/sample.sh"
# Steady, so that no capture catches the cursor mid-blink.
print -n '\\e[2 q'
`;

// What the screenshots look at, printed at startup: the 16 colours as foreground and
// background, the 256-colour cube and greys, true colour, every attribute and underline style,
// ligatures (one of them split by a colour change), and box-drawing and block characters. No
// emoji, which change with macOS.
const SAMPLE = `() {
  local i r g b
  printf '16 fg   '
  for i in {0..7}; do printf '\\e[%dm %2d ' $((30 + i)) $i; done
  for i in {8..15}; do printf '\\e[%dm %2d ' $((82 + i)) $i; done
  printf '\\e[0m\\n16 bg   '
  for i in {0..7}; do printf '\\e[%dm %2d ' $((40 + i)) $i; done
  for i in {8..15}; do printf '\\e[%dm %2d ' $((92 + i)) $i; done
  printf '\\e[0m\\n'
  for r in {0..5}; do
    printf '256     '
    for i in {0..35}; do printf '\\e[48;5;%dm  ' $((16 + r * 36 + i)); done
    printf '\\e[0m\\n'
  done
  printf 'greys   '
  for i in {232..255}; do printf '\\e[48;5;%dm   ' $i; done
  printf '\\e[0m\\ntrue    '
  for i in {0..71}; do
    if (( i < 36 )); then r=$(( 255 * (35 - i) / 35 )) g=$(( 255 * i / 35 )) b=0
    else r=0 g=$(( 255 * (71 - i) / 35 )) b=$(( 255 * (i - 36) / 35 )); fi
    printf '\\e[48;2;%d;%d;%dm ' $r $g $b
  done
  printf '\\e[0m\\n'
  printf 'attrs   \\e[1mbold\\e[0m \\e[2mdim\\e[0m \\e[3mitalic\\e[0m \\e[1;3mbold italic\\e[0m '
  printf '\\e[9mstrikethrough\\e[0m \\e[7minverse\\e[0m \\e[31;7mred inverse\\e[0m\\n'
  printf 'under   \\e[4;58:2::230:90:60msingle\\e[0m \\e[4:2;58:2::230:90:60mdouble\\e[0m '
  printf '\\e[4:3;58:2::230:90:60mcurly\\e[0m \\e[4:4;58:2::230:90:60mdotted\\e[0m '
  printf '\\e[4:5;58:2::230:90:60mdashed\\e[0m \\e[4mplain single\\e[0m\\n'
  printf 'ligs    -> => != === <= >= && ::   split =\\e[33m>\\e[0m\\n'
  printf 'box     ┌──┬──┐ ┏━━┳━━┓ ╔══╦══╗ ╭──╮  █▓▒░  ▀▄▌▐  ▁▂▃▄▅▆▇█\\n'
  printf '        │  │  │ ┃  ┃  ┃ ║  ║  ║ │  │  ▏▎▍▌▋▊▉  ▖▗▘▙▚▛▜▝▞▟\\n'
  printf '        ├──┼──┤ ┣━━╋━━┫ ╠══╬══╣ ╰──╯  ╱╲╳  ┄┅┈┉╌╍\\n'
  printf '        └──┴──┘ ┗━━┻━━┛ ╚══╩══╝\\n'
}
`;

/** The history (history.jsonl), so that the typed command line has a suggestion. */
const HISTORY = [
  { cmd: "git status", time: 1_765_000_000 },
  { cmd: SUGGESTED, time: 1_765_000_100 },
  { cmd: "echo hello", time: 1_765_000_200 },
]
  .map((entry) => `${JSON.stringify(entry)}\n`)
  .join("");

/**
 * The environment the app starts with: as little of this one as it needs, for the same look,
 * and temporary files in the home, so that they go with it.
 */
function caseEnv({ home }) {
  const tmp = path.join(home, "tmp");
  fs.mkdirSync(tmp, { mode: 0o700 });
  const env = {
    PATH: "/usr/bin:/bin:/usr/sbin:/sbin",
    LANG: "en_US.UTF-8",
    USER: os.userInfo().username,
    LOGNAME: os.userInfo().username,
    SHELL: "/bin/zsh",
    TMPDIR: `${tmp}/`,
  };
  if (process.env.__CF_USER_TEXT_ENCODING) env.__CF_USER_TEXT_ENCODING = process.env.__CF_USER_TEXT_ENCODING;
  return env;
}

// The sample cases: a command line typed, highlighted, with a suggestion.
async function typeLine({ pid }) {
  postKeys(pid, [SAMPLE_LINE]);
}

// The menu cases: Tab after `twdemo-` lists the alias and the two functions.
async function openMenu({ pid }) {
  postKeys(pid, ["twdemo-", KEY.tab]);
}

/** Waits until `file` holds `text`, at most `limit` ms; throws, saying what it held, if not. */
async function waitForFile(file, text, limit) {
  const until = Date.now() + limit;
  let held = null;
  while (Date.now() < until) {
    held = fs.existsSync(file) ? fs.readFileSync(file, "utf8") : null;
    if (held === text) return;
    await sleep(50);
  }
  throw new Error(`${path.basename(file)} held ${JSON.stringify(held)}, not ${JSON.stringify(text)}`);
}

// AT-18: with every feature off, Twominal is still a whole terminal. A command's output reaches
// a file; ⌃C stops `sleep 30` at once, so the next command runs within seconds. The file is in
// the shell's directory, the fresh home: `login` gives the shell the account's own HOME, so `~`
// would be the user's.
async function plainTerminal({ pid, home }) {
  const out = path.join(home.home, "out");
  postKeys(pid, ["echo at18 $((6*7)) > out", KEY.return]);
  await waitForFile(out, "at18 42\n", 5000);
  postKeys(pid, ["sleep 30", KEY.return]);
  await sleep(1000);
  postKeys(pid, [KEY.ctrlC]);
  await sleep(300);
  postKeys(pid, ["echo after >> out", KEY.return]);
  await waitForFile(out, "at18 42\nafter\n", 5000);
}

const PERMISSIONS = `
ObjC.import("CoreGraphics");
ObjC.bindFunction("CGPreflightScreenCaptureAccess", ["bool", []]);
ObjC.bindFunction("CGPreflightPostEventAccess", ["bool", []]);
function run() {
  return JSON.stringify({ screen: $.CGPreflightScreenCaptureAccess(), post: $.CGPreflightPostEventAccess() });
}`;

/** What stops the cases from running here, if anything; never changes a setting itself. */
function preflight() {
  if (process.platform !== "darwin") return ["The screenshot tests run on macOS only."];
  const problems = [];
  const access = JSON.parse(jxa(PERMISSIONS));
  const runner = "the app you run this from, such as Terminal";
  if (!access.screen) {
    problems.push(
      `Screen Recording permission is missing: allow ${runner}, in System Settings ▸ Privacy & Security ▸ Screen & System Audio Recording, then quit and reopen it.`,
    );
  }
  if (!access.post) {
    problems.push(
      `Accessibility permission is missing, which posting keys to Twominal needs: allow ${runner}, in System Settings ▸ Privacy & Security ▸ Accessibility, then quit and reopen it.`,
    );
  }
  if (increaseContrast()) {
    problems.push(
      "Increase Contrast is on, which gives Twominal other colours than the references': turn it off in System Settings ▸ Accessibility ▸ Display while these run.",
    );
  }
  if (!fs.existsSync(SRGB)) problems.push(`macOS's sRGB profile isn't at ${SRGB}.`);
  return problems;
}

/** Whether Increase Contrast is on; unset, as it is until first changed, is off. */
function increaseContrast() {
  try {
    const value = execFileSync("/usr/bin/defaults", ["read", "com.apple.universalaccess", "increaseContrast"], {
      encoding: "utf8",
      stdio: ["ignore", "pipe", "ignore"],
    });
    return value.trim() === "1";
  } catch {
    return false;
  }
}

/** Captures window `id` as it is, in the display's colours, to `raw`. */
function captureRaw(id, raw) {
  execFileSync("/usr/sbin/screencapture", ["-x", "-o", "-l", String(id), raw], { stdio: "ignore" });
  if (!fs.existsSync(raw)) throw new Error("screencapture made no image: is Screen Recording allowed?");
}

/** The capture at `raw`, in sRGB. */
function inSrgb(raw) {
  const srgb = raw.replace(/raw-(\d+)\.png$/, "srgb-$1.png");
  execFileSync("/usr/bin/sips", ["--matchTo", SRGB, raw, "--out", srgb], { stdio: "ignore" });
  return decode(fs.readFileSync(srgb));
}

/** One capture of window `id`, in sRGB. */
function captureOnce(id, dir, n) {
  const raw = path.join(dir, `raw-${n}.png`);
  captureRaw(id, raw);
  return inSrgb(raw);
}

/**
 * Captures the app's window until two captures in a row are the same, with the app in front so
 * that its window looks as it does in use.
 */
async function captureStable(pid, window, dir) {
  let previous = null;
  let behind = 0;
  for (let n = 0; n < CAPTURES; n++) {
    if (!activate(pid)) throw new Error("Twominal couldn't be brought to the front to capture it");
    const image = captureOnce(window.id, dir, n);
    // Another app came to the front meanwhile: the window may have dimmed.
    if (frontmost() !== pid) {
      behind++;
      previous = null;
      continue;
    }
    if (previous && equal(previous, image)) return { image, captures: n + 1 };
    previous = image;
    await sleep(250);
  }
  const why = behind ? `; another app took the front ${behind} times` : "";
  throw new Error(`the window didn't hold still for two captures in a row, in ${CAPTURES}${why}`);
}

/** How long after the page's first frame the window shows it, at most. */
const SHOWN_WITHIN = 100;
/**
 * When the splash's entrance has ended, in ms from its first frame (SPL-01). With Animations off
 * its delays still hold: the version and the cursor come in late.
 */
export const SPLASH_SETTLED = Math.max(
  MOTION.SPLASH.LOGO_MS,
  MOTION.SPLASH.TYPE_DELAY_MS + MOTION.SPLASH.TYPE_MS,
  MOTION.SPLASH.VERSION_DELAY_MS + MOTION.SPLASH.VERSION_MS,
  MOTION.SPLASH.CURSOR_DELAY_MS,
);

/**
 * The splash cases: the splash at a cold start, which stays until the shell is ready but 2 s at
 * most (SPL-03). The shell here takes longer, and with Animations off the splash stands still
 * once its entrance has ended. The window is captured throughout, as fast as it can be, and the
 * last two captures in a row the same are taken from those between that end and the splash's
 * closing, by the times the page recorded.
 */
async function captureSplash(app, window, log, dir) {
  const pid = app.child.pid;
  if (!activate(pid)) throw new Error("Twominal couldn't be brought to the front to capture it");
  const shots = [];
  const until = Date.now() + SPLASH.MAX_MS + 1000;
  for (let n = 0; Date.now() < until; n++) {
    const raw = path.join(dir, `raw-${n}.png`);
    const start = Date.now();
    try {
      captureRaw(window.id, raw);
    } catch {
      // The window may be still opening.
      continue;
    }
    shots.push({ raw, start, end: Date.now() });
  }
  if (frontmost() !== pid) throw new Error("another app took the front while the splash was captured");
  // The page writes what it recorded every 2 s. Its times count from the app's launch.
  const firstFrame = await waitFor(log, mark("first-frame"), 5000, app);
  const closed = await waitFor(log, mark("splash-closed"), 5000, app);
  const from = app.launched + firstFrame.t + SPLASH_SETTLED + SHOWN_WITHIN;
  const to = app.launched + closed.t;
  const during = shots.filter((shot) => shot.start >= from && shot.end <= to);
  let previous = null;
  let found = null;
  for (const shot of during) {
    const image = decode(fs.readFileSync(shot.raw));
    if (previous && equal(previous, image)) found = shot;
    previous = image;
  }
  if (found) return { image: inSrgb(found.raw), captures: shots.length };
  throw new Error(
    `the splash didn't hold still for two captures in a row while it was up: ${during.length} of ${shots.length} captures came between the end of its entrance and its closing, ${closed.t - firstFrame.t} ms after its first frame`,
  );
}

/** The pixel where the terminal's background shows, and how far it is from `expected`. */
export function backgroundCheck(image, scale, expected) {
  const x = image.width - Math.round(BACKGROUND_AT.right * scale);
  const y = image.height - Math.round(BACKGROUND_AT.bottom * scale);
  const at = (y * image.width + x) * 4;
  const found = [...image.data.subarray(at, at + 3)];
  const off = Math.max(...found.map((value, k) => Math.abs(value - expected[k])));
  return { x, y, found, off, pass: off <= BACKGROUND_SLACK };
}

const hex = (values) => `#${values.map((value) => value.toString(16).padStart(2, "0")).join("")}`;

/** Runs one case: launches the app, drives it, and captures its window. */
async function runCase(name, { binary, identifier }, dir, track) {
  const kase = CASES[name];
  const home = freshHome({
    prefix: "twominal-shot-",
    identifier,
    // Without links in it, so the shell's directory is the home and shows as `~`.
    parent: fs.realpathSync(os.tmpdir()),
    settings: settingsFor(kase),
    frame: FRAME,
    // The splash stays until the shell is ready, or its deadline: a program the startup files
    // run holds the shell back, and it is a zsh, which the title names as it would the shell.
    zshrc: kase.splash ? `zsh -fc 'sleep ${(SPLASH.MAX_MS + 3000) / 1000}; :'\n${ZSHRC}` : ZSHRC,
    files: {
      // No "Last login" line, whose time and terminal change.
      ".hushlogin": "",
      "zdot/sample.sh": SAMPLE,
      "data/history.jsonl": HISTORY,
    },
  });
  const app = launch(binary, home, { env: caseEnv(home) });
  track({ app, home });
  try {
    if (kase.splash) {
      const { image, captures } = await captureSplash(app, await waitForWindow(app), home.log, dir);
      // Found as it came on screen, the window may have been still opening.
      const window = appWindow(app.child.pid);
      if (!window) throw new Error("the window went away after the splash");
      const scale = Math.round((image.width / window.width) * 100) / 100;
      return { image, captures, scale, hover: pointerOver(window), window: { width: window.width, height: window.height } };
    }
    await waitFor(home.log, mark("ready"), 20_000, app);
    const window = await waitForWindow(app);
    // The prompt's names and the history load as it comes.
    await sleep(800);
    await kase.drive({ pid: app.child.pid, home });
    // The highlighting, suggestion or menu come a moment after the keys.
    await sleep(700);
    const shown = appWindow(app.child.pid) ?? window;
    const { image, captures } = await captureStable(app.child.pid, shown, dir);
    const scale = Math.round((image.width / window.width) * 100) / 100;
    const hover = pointerOver(shown);
    return { image, captures, scale, hover, window: { width: window.width, height: window.height } };
  } finally {
    await app.stop();
    removeHome(home);
    track(null);
  }
}

async function main() {
  let options;
  try {
    options = parseArgs(process.argv.slice(2));
  } catch (error) {
    console.error(error.message);
    process.exitCode = 2;
    return;
  }
  if (options.help) {
    console.log(USAGE);
    return;
  }
  const problems = preflight();
  if (problems.length) {
    console.error(`Can't take the screenshots yet:\n${problems.map((problem) => `- ${problem}`).join("\n")}`);
    process.exitCode = 2;
    return;
  }
  const binary = options.binary ? path.resolve(options.binary) : releaseBinary;
  if (options.build) buildRelease();
  if (!fs.existsSync(binary)) throw new Error(`no release build at ${binary}`);
  const colors = themeColors(themeSource());
  const macos = macosVersion();
  const referencesFile = path.join(here, "references.json");
  const references = fs.existsSync(referencesFile) ? JSON.parse(fs.readFileSync(referencesFile, "utf8")) : {};
  const outDir = path.join(here, "out");
  console.log(`Twominal at ${binary}, on macOS ${macos}${options.update ? ", updating the references" : ""}\n`);
  // A build made elsewhere may have another identifier, and so another data folder.
  const app = { binary, identifier: options.build ? IDENTIFIER : await dataFolderName(binary) };
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "twominal-captures-"));

  // Whatever runs when this is stopped, the app it launched goes too, and its home.
  let running = null;
  const stopRunning = () => {
    if (running) {
      running.app.child.kill("SIGKILL");
      removeHome(running.home);
    }
    fs.rmSync(dir, { recursive: true, force: true });
    process.exit(130);
  };
  process.once("SIGINT", stopRunning);
  process.once("SIGTERM", stopRunning);
  const before = frontmost();

  const failures = [];
  try {
    for (const name of options.cases) {
      const started = Date.now();
      const fail = (why, images = {}) => {
        fs.mkdirSync(outDir, { recursive: true });
        for (const [suffix, image] of Object.entries(images)) {
          if (image) fs.writeFileSync(path.join(outDir, `${name}${suffix}.png`), encode(image));
        }
        failures.push(name);
        console.log(`${name.padEnd(13)} FAILED (${((Date.now() - started) / 1000).toFixed(1)} s): ${why}`);
      };
      let shot;
      try {
        shot = await runCase(name, app, dir, (current) => (running = current));
      } catch (error) {
        fail(error.message);
        continue;
      }
      const { image, captures, scale, hover, window } = shot;
      const seconds = ((Date.now() - started) / 1000).toFixed(1);
      const expected = rgb(colors[CASES[name].theme]["term-bg"]);
      const background = backgroundCheck(image, scale, expected);
      if (!background.pass) {
        fail(
          `the terminal's background at (${background.x}, ${background.y}) is ${hex(background.found)}, not the ${CASES[name].theme} theme's --term-bg ${hex(expected)}`,
          { "": image },
        );
        continue;
      }
      const file = path.join(here, referenceName(name, scale));
      const shape = `${image.width}×${image.height} px, ${captures} captures`;
      if (options.update) {
        fs.writeFileSync(file, encode(image));
        references[name] = { macOS: macos, scale, window };
        console.log(`${name.padEnd(13)} updated ${path.relative(root, file)} (${shape}, ${seconds} s)`);
        continue;
      }
      const recorded = references[name];
      const otherMacos =
        recorded && recorded.macOS !== macos
          ? ` The reference was made on macOS ${recorded.macOS}, this is ${macos}: if only macOS's drawing changed, check the images and run with --update.`
          : "";
      if (!fs.existsSync(file)) {
        fail(`no reference ${path.relative(root, file)} for a ${scale}x display; run with --update to make it.`, { "": image });
        continue;
      }
      const result = compare(decode(fs.readFileSync(file)), image, { channel: CHANNEL, ratio: options.tolerance / 100 });
      if (result.sizeMismatch) {
        const size = recorded?.window ? ` (${recorded.window.width}×${recorded.window.height} pt)` : "";
        fail(
          `the window is ${window.width}×${window.height} pt, ${image.width}×${image.height} px; the reference${size} is another size.${otherMacos}`,
          { "": image },
        );
        continue;
      }
      const percent = (result.ratio * 100).toFixed(3);
      if (!result.pass) {
        const pointer = hover ? " The mouse pointer was over the window, where it can show a hover: keep it away while these run." : "";
        fail(
          `${result.differing} of ${result.total} pixels differ (${percent} %, more than ${options.tolerance} %); see tests/screenshots/out/${name}.png and ${name}.diff.png.${pointer}${otherMacos}`,
          { "": image, ".diff": result.diff },
        );
        continue;
      }
      console.log(`${name.padEnd(13)} ok (${result.differing} pixels differ, ${percent} %; ${shape}, ${seconds} s)`);
    }
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
    process.removeListener("SIGINT", stopRunning);
    process.removeListener("SIGTERM", stopRunning);
    // Back to the app that was in front before.
    if (before && before !== process.pid) activate(before);
  }
  if (options.update) {
    const sorted = Object.fromEntries(Object.entries(references).sort(([a], [b]) => a.localeCompare(b)));
    fs.writeFileSync(referencesFile, `${JSON.stringify(sorted, null, 2)}\n`);
  }
  console.log(failures.length ? `\n${failures.length} failed: ${failures.join(", ")}.` : "\nAll screenshots match.");
  process.exitCode = failures.length ? 1 : 0;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) await main();
