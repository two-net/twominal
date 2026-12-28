#!/usr/bin/env node
// Measures the release build against the performance targets (SRS §5.1) that only the running
// app can show:
//
//   startup   the first frame (PERF-01): the window on screen in the theme's colours, and the
//             page's first paint in it; the prompt accepting input (PERF-02)
//   flood     printing 1,000,000 lines of 80 characters, and how long input could wait meanwhile
//             (AT-16, PERF-05)
//   idle      CPU of an idle window with a blinking cursor (PERF-08)
//   hidden    no frames drawn while the window is hidden, with output streaming (PERF-08)
//   memory    one tab with a full scrollback, and each tab more (PERF-07)
//
//   node tests/perf/measure.mjs [--no-build] [--binary PATH] [--runs N] [scenario ...]
//
// Each launch gets a fresh home of its own, so the user's settings, history and shell startup
// files play no part: zsh starts with empty startup files. With TWOMINAL_PERF the app records
// what it measures in a log, which this reads. Key presses, completions, scrolling and Find need
// real input: run the app with TWOMINAL_PERF=<file> and use it, then `--summarize <file>`.
// Needs only Node's standard library and macOS's own tools; what launching shares with the
// screenshot tests is in tests/harness.mjs.

import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

import {
  buildRelease,
  entries,
  freshHome,
  hideApp,
  KEY,
  launch as launchApp,
  macosVersion,
  mark,
  postKeys,
  releaseBinary,
  sleep,
  waitFor,
  waitForWindow,
  watchWindow,
} from "../harness.mjs";

const SCENARIOS = ["startup", "flood", "idle", "hidden", "memory"];

const args = process.argv.slice(2);
const option = (name) => {
  const at = args.indexOf(name);
  if (at < 0) return null;
  const [, value] = args.splice(at, 2);
  return value;
};
const flag = (name) => {
  const at = args.indexOf(name);
  if (at >= 0) args.splice(at, 1);
  return at >= 0;
};

// Another build to measure, such as an older one to compare with; it isn't built.
const given = option("--binary");
const binary = given ? path.resolve(given) : releaseBinary;

/** Launches the app in `home`, recording measurements unless `record` is false. */
const launch = (home, options) => launchApp(binary, home, options);

const results = [];

/** Records one measurement against its target; `pass` is null when there is no verdict. */
function result(id, what, measured, target, pass) {
  results.push({ id, what, measured, target, pass });
  const verdict = pass === null ? "" : pass ? "  ok" : "  MISSED";
  console.log(`${id.padEnd(8)} ${what}: ${measured} (target ${target})${verdict}`);
}

const ms = (value) => `${value.toFixed(0)} ms`;
const median = (values) => [...values].sort((a, b) => a - b)[Math.floor(values.length / 2)];
const percentile = (values, share) => {
  const sorted = [...values].sort((a, b) => a - b);
  return sorted[Math.min(sorted.length - 1, Math.max(0, Math.ceil(sorted.length * share) - 1))];
};

/** The WebKit processes started since `launched` (ms since the epoch): the app's own. */
function webkitProcesses(launched) {
  const now = Date.now();
  const out = execFileSync("/bin/ps", ["-axo", "pid=,etime=,comm="], { encoding: "utf8" });
  return out
    .split("\n")
    .map((line) => line.trim().match(/^(\d+)\s+(\S+)\s+(.*)$/))
    .filter((match) => match && /com\.apple\.WebKit\./.test(match[3]))
    .filter((match) => now - elapsedMs(match[2]) >= launched - 1500)
    .map((match) => Number(match[1]));
}

/** `ps`'s elapsed time, [[dd-]hh:]mm:ss, in ms. */
function elapsedMs(text) {
  const [days, clock] = text.includes("-") ? text.split("-") : [0, text];
  const parts = clock.split(":").map(Number);
  while (parts.length < 3) parts.unshift(0);
  return ((Number(days) * 24 + parts[0]) * 3600 + parts[1] * 60 + parts[2]) * 1000;
}

/** CPU time used by `pids`, in seconds. */
function cpuSeconds(pids) {
  let total = 0;
  for (const pid of pids) {
    try {
      const text = execFileSync("/bin/ps", ["-o", "time=", "-p", String(pid)], { encoding: "utf8" }).trim();
      total += text
        .split(":")
        .map(Number)
        .reduce((sum, part) => sum * 60 + part, 0);
    } catch {
      // It has exited.
    }
  }
  return total;
}

/** Memory footprint of `pids`, in MB. */
function footprintMB(pids) {
  let total = 0;
  for (const pid of pids) {
    try {
      const text = execFileSync("/usr/bin/footprint", ["-p", String(pid)], { encoding: "utf8" });
      const match = text.match(/Footprint:\s*([\d.]+)\s*(KB|MB|GB)/);
      if (match) total += Number(match[1]) * { KB: 1 / 1024, MB: 1, GB: 1024 }[match[2]];
    } catch {
      // It has exited.
    }
  }
  return total;
}

async function startup(runs) {
  for (const splash of [true, false]) {
    const windows = [];
    const paints = [];
    const ready = [];
    // The first launch after a build reads the binary from disk; it isn't counted.
    for (let run = 0; run <= runs; run++) {
      const home = freshHome({ splash });
      const watcher = await watchWindow();
      const app = launch(home);
      watcher.launched(app);
      try {
        const frame = await waitFor(home.log, mark("first-frame"), 10_000, app);
        const prompt = await waitFor(home.log, mark("ready"), 10_000, app);
        const shown = await watcher.shown;
        if (!shown) throw new Error("the window never came on screen");
        if (run > 0) {
          windows.push(shown - app.launched);
          paints.push(frame.t);
          ready.push(prompt.t);
        }
      } finally {
        await app.stop();
      }
    }
    const label = splash ? "splash on" : "splash off";
    // The window comes on screen in the theme's colours (SPL-02), then the page paints in it.
    result(
      "PERF-01",
      `first frame: the window on screen, ${label} (median of ${runs}, max)`,
      `${ms(median(windows))}, ${ms(Math.max(...windows))}`,
      "≤ 300 ms",
      Math.max(...windows) <= 300,
    );
    result(
      "PERF-01",
      `the page's first paint in it, ${label} (median of ${runs}, max)`,
      `${ms(median(paints))}, ${ms(Math.max(...paints))}`,
      "for reference",
      null,
    );
    if (!splash) {
      result(
        "PERF-02",
        `prompt accepts input, empty startup files (median of ${runs}, max)`,
        `${ms(median(ready))}, ${ms(Math.max(...ready))}`,
        "≤ 1,000 ms",
        Math.max(...ready) <= 1000,
      );
    }
  }
}

async function flood() {
  const home = freshHome();
  // Once, at the first prompt, timed by the shell itself; the app goes on drawing meanwhile.
  const done = path.join(home.home, "flood.json");
  const zshrc = `zmodload zsh/datetime
__perf_flood() {
  precmd_functions=(\${precmd_functions:#__perf_flood})
  local start=$EPOCHREALTIME
  yes "$(printf %080d 0)" | head -n 1000000
  print -r -- "{\\"start\\": $start, \\"seconds\\": $(( EPOCHREALTIME - start ))}" > ${JSON.stringify(done)}
}
precmd_functions+=(__perf_flood)
`;
  fs.writeFileSync(path.join(home.zdot, ".zshrc"), zshrc);
  const app = launch(home);
  try {
    const deadline = Date.now() + 30_000;
    while (!fs.existsSync(done) && Date.now() < deadline) await sleep(50);
    if (!fs.existsSync(done)) throw new Error(`the flood didn't finish: ${app.errors}`);
    const { start, seconds } = JSON.parse(fs.readFileSync(done, "utf8"));
    // Let the page and the sessions write out what they saw.
    await sleep(2500);
    const log = entries(home.log);
    // What was measured while the lines were printed, in ms since the launch. The app's own
    // count starts a little before the spawn this knows of, which only narrows the window.
    const from = start * 1000 - app.launched;
    const until = from + seconds * 1000;
    const during = (entry) => entry.t - entry.periodMs >= from && entry.t <= until + 500;
    const output = log.filter((entry) => entry.kind === "frames" && entry.reason === "output");
    const gaps = output.map((entry) => entry.maxGapMs);
    const turns = log.filter((entry) => entry.kind === "worker" && during(entry)).map((entry) => entry.maxTurnMs);
    const waits = log.filter((entry) => entry.kind === "main-thread" && during(entry)).map((entry) => entry.maxWaitMs);
    const drawn = output.reduce((sum, entry) => sum + entry.frames, 0);
    result("AT-16", "1,000,000 lines of 80 characters", `${seconds.toFixed(2)} s`, "≤ 5 s", seconds <= 5);
    result(
      "PERF-05",
      `longest the page was busy while output streamed (${drawn} frames drawn)`,
      gaps.length ? ms(Math.max(...gaps)) : "no frames",
      "≤ 100 ms",
      gaps.length > 0 && Math.max(...gaps) <= 100,
    );
    result(
      "PERF-05",
      "longest a keystroke could wait in the session",
      turns.length ? ms(Math.max(...turns)) : "n/a",
      "≤ 100 ms",
      turns.length > 0 && Math.max(...turns) <= 100,
    );
    result(
      "PERF-05",
      "longest a keystroke could wait on the main thread",
      waits.length ? ms(Math.max(...waits)) : "n/a",
      "≤ 100 ms",
      waits.length > 0 && Math.max(...waits) <= 100,
    );
  } finally {
    await app.stop();
  }
}

async function idle() {
  // No recording: nothing but the app itself runs.
  const home = freshHome();
  const app = launch(home, { record: false });
  try {
    await sleep(6000);
    const pids = [app.child.pid, ...webkitProcesses(app.launched)];
    const seconds = 30;
    const before = cpuSeconds(pids);
    await sleep(seconds * 1000);
    const used = cpuSeconds(pids) - before;
    const percent = (used / seconds) * 100;
    result(
      "PERF-08",
      `idle window with a blinking cursor, ${pids.length} processes, over ${seconds} s`,
      `${percent.toFixed(2)} % CPU`,
      "≤ 1 %",
      percent <= 1,
    );
  } finally {
    await app.stop();
  }
}

async function hidden() {
  // Output starts once the window is hidden, and goes on for a while.
  const zshrc = `__perf_output() {
  precmd_functions=(\${precmd_functions:#__perf_output})
  sleep 3
  for i in {1..40}; do seq 1 5000; sleep 0.1; done
}
precmd_functions+=(__perf_output)
`;
  const home = freshHome({ zshrc });
  const app = launch(home);
  try {
    await waitFor(home.log, mark("first-frame"), 10_000, app);
    await sleep(1000);
    const hiddenAt = Date.now() - app.launched;
    if (!hideApp(app.child.pid)) {
      result("PERF-08", "frames drawn while hidden", "skipped: can't hide the app (allow scripting System Events)", "0", null);
      return;
    }
    await sleep(9000);
    const log = entries(home.log);
    // The periods in which the session handled output, after the page heard it was hidden.
    const workers = log.filter((entry) => entry.kind === "worker" && entry.t > hiddenAt + 2500);
    const frames = workers.reduce((sum, entry) => sum + entry.frames, 0);
    const pageFrames = log
      .filter((entry) => entry.kind === "page-frames" && entry.t > hiddenAt + 2500)
      .reduce((sum, entry) => sum + entry.received, 0);
    result(
      "PERF-08",
      `frames drawn while hidden, with output streaming (${workers.length} periods)`,
      `${frames} drawn, ${pageFrames} reached the page`,
      "0",
      workers.length > 0 && frames === 0,
    );
  } finally {
    await app.stop();
  }
}

/** How many processes `pid` started itself that still run: for the app, one shell a tab. */
function childCount(pid) {
  const out = execFileSync("/bin/ps", ["-axo", "ppid="], { encoding: "utf8" });
  return out.split("\n").filter((line) => Number(line) === pid).length;
}

/** Opens `count` more tabs in the app with ⌘T, as every launch starts with one (TERM-18). */
async function openTabs(app, count) {
  await waitForWindow(app);
  await sleep(2000);
  const { pid } = app.child;
  const wanted = childCount(pid) + count;
  postKeys(pid, Array(count).fill(KEY.newTab));
  const until = Date.now() + 5000;
  while (childCount(pid) < wanted) {
    if (Date.now() > until) throw new Error("the tabs didn't open (allow posting keys, in Accessibility)");
    await sleep(100);
  }
}

/** The app's memory once it has settled with `moreTabs` tabs more, with all its WebKit processes. */
async function settledMemory(home, waitMs, moreTabs = 0) {
  const app = launch(home, { record: false });
  try {
    if (moreTabs) await openTabs(app, moreTabs);
    await sleep(waitMs);
    return footprintMB([app.child.pid, ...webkitProcesses(app.launched)]);
  } finally {
    await app.stop();
  }
}

async function memory() {
  // 12,000 lines fill the 10,000 lines of scrollback.
  const full = await settledMemory(freshHome({ zshrc: "seq -w 1 12000\n" }), 8000);
  result("PERF-07", "one window, one tab, full scrollback", `${full.toFixed(0)} MB`, "≤ 200 MB", full <= 200);
  const one = await settledMemory(freshHome(), 8000);
  let four;
  try {
    four = await settledMemory(freshHome(), 10_000, 3);
  } catch (error) {
    // Posting keys needs permission (Privacy & Security ▸ Accessibility).
    result("PERF-07", "each tab more, empty scrollback", `skipped: ${error.message.split("\n")[0]}`, "≤ 30 MB", null);
    return;
  }
  const perTab = (four - one) / 3;
  result("PERF-07", "each tab more, empty scrollback", `${perTab.toFixed(1)} MB`, "≤ 30 MB", perTab <= 30);
}

/** Latencies and frames in a log from a session with real input. */
function summarize(log) {
  const all = entries(log);
  const samples = new Map();
  for (const entry of all.filter((entry) => entry.kind === "latency")) {
    samples.set(entry.name, [...(samples.get(entry.name) ?? []), ...entry.ms]);
  }
  const targets = {
    "key:commandLine": ["PERF-03", 20],
    "key:program": ["PERF-03", 20],
    highlight: ["PERF-03", 20],
    suggestion: ["PERF-04", 50],
    completion: ["PERF-04", 100],
    "completion-filter": ["PERF-04", 100],
    find: ["PERF-09", 300],
  };
  for (const [name, values] of samples) {
    const [id, target] = targets[name] ?? ["", Infinity];
    const p95 = percentile(values, 0.95);
    result(
      id,
      `${name}, p95 of ${values.length}`,
      `${p95.toFixed(1)} ms (median ${median(values).toFixed(1)})`,
      `≤ ${target} ms`,
      p95 <= target,
    );
  }
  for (const why of ["scroll", "animation", "output"]) {
    const frames = all.filter((entry) => entry.kind === "frames" && entry.reason === why);
    if (!frames.length) continue;
    const drawn = frames.reduce((sum, entry) => sum + entry.frames, 0);
    const dropped = frames.reduce((sum, entry) => sum + entry.dropped, 0);
    const share = (dropped / (drawn + dropped)) * 100;
    result(
      why === "output" ? "" : "PERF-06",
      `dropped frames while ${why === "scroll" ? "scrolling" : why === "animation" ? "animating" : "taking output"} (${drawn} frames)`,
      `${share.toFixed(2)} %`,
      "≤ 1 %",
      why === "output" ? null : share <= 1,
    );
  }
  const hiddenFrames = all
    .filter((entry) => entry.kind === "page-frames")
    .reduce((sum, entry) => sum + entry.hidden, 0);
  result("PERF-08", "frames that reached a hidden page", String(hiddenFrames), "0", hiddenFrames === 0);
}

async function main() {
  const summarizeLog = option("--summarize");
  if (summarizeLog) {
    summarize(summarizeLog);
    return;
  }
  const runs = Number(option("--runs") ?? 10);
  const build = !flag("--no-build") && !given;
  const chosen = args.length ? args : SCENARIOS;
  for (const name of chosen) if (!SCENARIOS.includes(name)) throw new Error(`no scenario "${name}"`);
  if (build) buildRelease();
  if (!fs.existsSync(binary)) throw new Error(`no release build at ${binary}`);
  console.log(`Twominal at ${binary}, on ${os.cpus()[0].model}, macOS ${macosVersion()}\n`);
  const scenarios = { startup: () => startup(runs), flood, idle, hidden, memory };
  for (const name of chosen) await scenarios[name]();
  const missed = results.filter((entry) => entry.pass === false);
  console.log(missed.length ? `\n${missed.length} missed.` : "\nAll measured targets met.");
  process.exitCode = missed.length ? 1 : 0;
}

await main();
