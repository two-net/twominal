// The page keeps to the architecture of SRS §6 (ARC-01, ARC-02). The rules come from the documents
// themselves: which component each module belongs to from the README's Architecture table, and
// which components each may depend on from §6's "Depends on" column. Every module's imports are
// checked against them.

import assert from "node:assert/strict";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";

const root = new URL("../../", import.meta.url).pathname;
const read = (path) => readFileSync(join(root, path), "utf8");

/** The rows of the first Markdown table after `heading`, each as its cells, header and rule left out. */
function tableAfter(markdown, heading) {
  const start = markdown.indexOf(heading);
  assert.ok(start >= 0, `${heading} is in the document`);
  const lines = markdown.slice(start).split("\n");
  const first = lines.findIndex((line) => line.startsWith("|"));
  const rows = [];
  for (const line of lines.slice(first)) {
    if (!line.startsWith("|")) break;
    rows.push(line.slice(1, line.endsWith("|") ? -1 : undefined).split("|").map((cell) => cell.trim()));
  }
  return rows.slice(2);
}

/** A component's name as both documents can say it: "Platform layer (thin)" is "platform layer". */
const componentName = (name) => name.replace(/\s*\(.*?\)/g, "").trim().toLowerCase();

const NONE = "none";

/** Module (without `.js`) → component, from the README's Architecture table. */
function componentMap(readme) {
  const rows = tableAfter(readme, "## Architecture");
  const map = new Map();
  const listed = [];
  for (const [component, , page = ""] of rows) {
    const name = /^None\b/.test(component) ? NONE : componentName(component);
    for (const [, module] of page.matchAll(/`([^`]+)`/g)) {
      listed.push(module);
      map.set(module, name);
    }
  }
  return { map, listed, components: rows.map(([component]) => (/^None\b/.test(component) ? NONE : componentName(component))) };
}

/** Component → the components it may depend on, from SRS §6. */
function allowedEdges(srs) {
  const rows = tableAfter(srs, "## 6. Architecture overview");
  const edges = new Map();
  for (const [component, , dependsOn] of rows) {
    const targets = dependsOn
      .split(",")
      .map(componentName)
      .filter((name) => name && name !== "nothing" && name !== "operating system");
    edges.set(componentName(component), new Set(targets));
  }
  return edges;
}

/**
 * Every module `source` imports: static imports and re-exports, over several lines too, imports
 * for their effects alone, and `import("…")` anywhere, the type imports of JSDoc comments
 * included. A dynamic import of anything but a string literal is returned as `null`.
 */
export function importsOf(source) {
  const specifiers = [];
  // Comments go, except for what JSDoc imports, which is read from the whole text below.
  const code = source.replace(/\/\*[\s\S]*?\*\//g, " ").replace(/(^|[^:"'`\\])\/\/.*$/gm, "$1");
  const statement = /(?:^|[;}\n])\s*(?:import|export)\b([^;'"`]*?)\bfrom\s*(["'])([^"'\n]+)\2/g;
  for (const [, , , specifier] of code.matchAll(statement)) specifiers.push(specifier);
  for (const [, , specifier] of code.matchAll(/(?:^|[;\n])\s*import\s*(["'])([^"'\n]+)\1/g)) specifiers.push(specifier);
  for (const [, argument] of source.matchAll(/\bimport\s*\(\s*([^)]*?)\s*\)/g)) {
    const literal = /^(["'`])([^"'`$]+)\1$/.exec(argument);
    specifiers.push(literal ? literal[2] : null);
  }
  return specifiers;
}

test("imports are found however they are written", () => {
  const source = `
import { a } from "./a.js";
import {
  b,
  c,
} from './b.js';
import "./effect.js";
export { d } from "./d.js";
export * from "./e.js";
// import { commented } from "./commented.js";
/* import { hidden } from "./hidden.js"; */
/** @param {import("./typed.js").Type} value */
const url = "http://example/not-a-comment";
const later = await import("./later.js");
const named = await import(name);
`;
  assert.deepEqual(importsOf(source), [
    "./a.js",
    "./b.js",
    "./d.js",
    "./e.js",
    "./effect.js",
    "./typed.js",
    "./later.js",
    null,
  ]);
});

const readme = read("README.md");
const srs = read("SRS.md");
const { map, listed, components } = componentMap(readme);
const allowed = allowedEdges(srs);
const modules = readdirSync(join(root, "src/js"))
  .filter((name) => name.endsWith(".js"))
  .map((name) => name.slice(0, -3))
  .sort();
const graph = new Map(
  modules.map((module) => [module, importsOf(read(`src/js/${module}.js`))]),
);

test("§6's components depend on one another without a cycle (ARC-02)", () => {
  assert.equal(allowed.size, 7, "six components and the platform layer");
  for (const targets of allowed.values()) {
    for (const target of targets) assert.ok(allowed.has(target), `${target} is a component of §6`);
  }
  assert.equal(allowed.get("terminal core").size, 0, "the Terminal Core depends on nothing");
  const visiting = new Set();
  const done = new Set();
  const visit = (component, path) => {
    assert.ok(!visiting.has(component), `a cycle: ${[...path, component].join(" → ")}`);
    if (done.has(component)) return;
    visiting.add(component);
    for (const target of allowed.get(component)) visit(target, [...path, component]);
    visiting.delete(component);
    done.add(component);
  };
  for (const component of allowed.keys()) visit(component, []);
});

test("every module of the page belongs to exactly one component (ARC-01)", () => {
  for (const component of components) {
    assert.ok(component === NONE || allowed.has(component), `the README's "${component}" is a component of §6`);
  }
  for (const module of modules) {
    const rows = listed.filter((name) => name === module).length;
    assert.equal(rows, 1, `src/js/${module}.js is in ${rows} rows of the README's Architecture table`);
  }
  for (const module of listed) {
    assert.ok(modules.includes(module), `the README lists ${module}, which src/js doesn't have`);
  }
});

test("modules import only modules of the page, by a literal path", () => {
  for (const [module, specifiers] of graph) {
    for (const specifier of specifiers) {
      assert.notEqual(specifier, null, `${module}.js imports a path it works out as it runs`);
      const name = /^\.\/([\w-]+)\.js$/.exec(specifier)?.[1];
      assert.ok(name, `${module}.js imports ${specifier}, which isn't ./<module>.js`);
      assert.ok(existsSync(join(root, "src/js", `${name}.js`)), `${module}.js imports ${specifier}, which doesn't exist`);
    }
  }
});

test("only the platform layer, ipc.js, reaches Tauri and the window (POR-02)", () => {
  const pages = [...modules.map((module) => `src/js/${module}.js`), "src/index.html", "src/settings.html"];
  for (const path of pages.filter((path) => path !== "src/js/ipc.js")) {
    assert.doesNotMatch(read(path), /__TAURI(?:_INTERNALS)?__/, `${path} reaches Tauri itself, not through ipc.js`);
  }
  assert.match(read("src/js/ipc.js"), /window\.__TAURI__/);
});

/** The modules `module` imports, by name. */
const importsFrom = (module) => graph.get(module).map((specifier) => /^\.\/([\w-]+)\.js$/.exec(specifier)?.[1]);

test("each component depends only on those §6 lets it (ARC-02)", () => {
  for (const module of modules) {
    const from = map.get(module);
    for (const imported of importsFrom(module)) {
      const to = map.get(imported);
      const edge = `${module} (${from}) imports ${imported} (${to})`;
      // Measuring and testing may be used by anything, and use only each other and the platform.
      if (from === NONE) {
        assert.ok(to === NONE || to === "platform layer", edge);
        continue;
      }
      if (to === NONE || to === from) continue;
      assert.ok(allowed.get(from).has(to), edge);
    }
  }
});

test("the modules of the page import one another without a cycle (ARC-02)", () => {
  const visiting = [];
  const done = new Set();
  const visit = (module) => {
    const at = visiting.indexOf(module);
    assert.equal(at, -1, `a cycle: ${[...visiting.slice(at), module].join(" → ")}`);
    if (done.has(module)) return;
    visiting.push(module);
    for (const imported of importsFrom(module)) visit(imported);
    visiting.pop();
    done.add(module);
  };
  for (const module of modules) visit(module);
});

test("each window's page starts from its own entry module, which nothing imports", () => {
  const entries = { "src/index.html": "main", "src/settings.html": "settings-window" };
  for (const [page, entry] of Object.entries(entries)) {
    const scripts = [...read(page).matchAll(/<script\b[^>]*>/g)].map(([tag]) => /\bsrc="([^"]*)"/.exec(tag)?.[1] ?? "inline");
    assert.deepEqual(scripts, [`js/${entry}.js`], `${page} loads ${scripts.join(", ")}`);
  }
  for (const module of modules) {
    for (const entry of Object.values(entries)) {
      assert.ok(!importsFrom(module).includes(entry), `${module}.js imports ${entry}.js`);
    }
  }
});
