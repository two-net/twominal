// Twominal supports the current and previous major macOS releases (SRS POR-01). The oldest it
// opens on is the bundle's minimum system version: macOS checks it before starting the app, and
// the release build targets it.

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { platform } from "node:os";
import { test } from "node:test";

const root = new URL("../../", import.meta.url);
const read = (path) => readFileSync(new URL(path, root), "utf8");
const minimum = JSON.parse(read("src-tauri/tauri.conf.json")).bundle?.macOS?.minimumSystemVersion;
const major = (version) => Number(String(version).split(".")[0]);

test("the bundle names the oldest macOS it opens on", () => {
  assert.match(String(minimum), /^\d+\.\d+$/, "bundle.macOS.minimumSystemVersion in tauri.conf.json");
});

// The current release is this Mac's or a newer one: CI's runners keep to the one before for
// months. Apple names each September's release after the next year, as macOS 26 in 2025, so
// from October on, the next year's is current.
const currentRelease = (running) => {
  const now = new Date();
  return Math.max(major(running), now.getFullYear() - 2000 + (now.getMonth() >= 9 ? 1 : 0));
};

test("the macOS release before the current one is supported (POR-01)", { skip: platform() !== "darwin" }, () => {
  const running = execFileSync("/usr/bin/sw_vers", ["-productVersion"], { encoding: "utf8" }).trim();
  const current = currentRelease(running);
  const previous = current - 1;
  assert.ok(major(minimum) <= previous, `the minimum, macOS ${minimum}, leaves out macOS ${previous}, the release before macOS ${current}`);
});

test("the README names the oldest macOS supported", () => {
  const readme = read("README.md");
  const start = readme.indexOf("\n## Portability");
  assert.ok(start >= 0, "the README has a Portability section");
  const section = readme.slice(start, readme.indexOf("\n## ", start + 1));
  assert.match(section, new RegExp(`\\bmacOS ${major(minimum)}\\b`));
});
