// Nothing typed, shown, remembered or set in Twominal leaves the Mac (SEC-01, C-04, SRS §3.4).
// These checks keep it so: the page may talk only to the app, the app is given nothing that
// reaches the network, and no part of the page asks for anything from elsewhere.

import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";

const root = new URL("../../", import.meta.url).pathname;
const read = (path) => readFileSync(join(root, path), "utf8");

/** Every file under `dir`, relative to the repository. */
function filesUnder(dir) {
  return readdirSync(join(root, dir), { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name);
    return entry.isDirectory() ? filesUnder(path) : [path];
  });
}

test("the page may connect to the app alone", () => {
  const csp = JSON.parse(read("src-tauri/tauri.conf.json")).app.security.csp;
  const directives = Object.fromEntries(
    csp.split(";").map((directive) => {
      const [name, ...sources] = directive.trim().split(/\s+/);
      return [name, sources];
    }),
  );
  assert.deepEqual(directives["default-src"], ["'self'"]);
  assert.deepEqual(directives["connect-src"], ["ipc:", "http://ipc.localhost"]);
  for (const [name, sources] of Object.entries(directives)) {
    for (const source of sources) {
      assert.ok(
        ["'self'", "ipc:", "http://ipc.localhost", "data:"].includes(source),
        `${name} lets the page reach ${source}`,
      );
    }
  }
});

test("the app is given nothing that reaches the network", () => {
  const capabilities = JSON.parse(read("src-tauri/capabilities/default.json"));
  for (const permission of capabilities.permissions) {
    const name = typeof permission === "string" ? permission : permission.identifier;
    assert.match(name, /^core:/, `${name} is more than the windows need`);
  }
  const manifest = read("src-tauri/Cargo.toml");
  const network = [
    "reqwest",
    "ureq",
    "hyper",
    "curl",
    "tauri-plugin-http",
    "tauri-plugin-updater",
    "tauri-plugin-opener",
    "tauri-plugin-shell",
  ];
  for (const crate of network) {
    assert.doesNotMatch(manifest, new RegExp(`^${crate}\\s*=`, "m"), `${crate} is a dependency`);
  }
});

test("no part of the page asks anything of the network", () => {
  const files = filesUnder("src").filter((path) => /\.(js|html|css)$/.test(path));
  assert.ok(files.length > 10);
  for (const path of files) {
    const text = read(path);
    const apis = [
      /XMLHttpRequest/,
      /WebSocket/,
      /EventSource/,
      /sendBeacon/,
      /window\.open\b/,
      /(window|globalThis|self)\.fetch\b/,
      /\bimportScripts\b/,
    ];
    for (const api of apis) {
      assert.doesNotMatch(text, api, `${path} uses ${api.source}`);
    }
    // The SVG namespace is a name, never fetched.
    const urls = [...text.matchAll(/\b(?:https?|wss?|ftp):\/\/[^\s"'`)]+/g)].map(([url]) => url);
    assert.deepEqual(
      urls.filter((url) => url !== "http://www.w3.org/2000/svg"),
      [],
      `${path} names a place on the network`,
    );
  }
});
