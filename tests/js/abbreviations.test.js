import assert from "node:assert/strict";
import { test } from "node:test";

import { checkAbbreviations, mayExpand, validName } from "../../src/js/abbreviations.js";

test("only a word ending in an abbreviation's name is worth asking about (SCL-50)", () => {
  const abbreviations = [{ name: "gco" }, { name: "L" }];
  assert.equal(mayExpand("gco", abbreviations), true);
  assert.equal(mayExpand("ls | gco", abbreviations), true);
  assert.equal(mayExpand("cat x L", abbreviations), true);
  // The backend tells `xgco` and `echo gco` apart, with the shell's syntax.
  assert.equal(mayExpand("xgco", abbreviations), true);
  assert.equal(mayExpand("gc", abbreviations), false);
  assert.equal(mayExpand("gco ", abbreviations), false);
  assert.equal(mayExpand("gco", []), false);
  assert.equal(mayExpand("gco", undefined), false);
});

test("names are one word with nothing a shell reads specially, as the backend checks", () => {
  for (const name of ["gco", "g", "k8s", "git.co", "a_b-c+d", "x:y,z@w%", "é2"]) {
    assert.equal(validName(name), true, name);
  }
  for (const name of ["", "-x", "g co", "g$", "a'b", "a;b", "a|b", "a/b", "~x", "a=b", "a*"]) {
    assert.equal(validName(name), false, name);
  }
});

test("the dialog's rows are checked and trimmed, blank ones left out (SCL-52)", () => {
  const row = (name, expansion, description = "", anywhere = false) => ({ name, expansion, description, anywhere });
  const { valid, problems } = checkAbbreviations([
    row(" gco ", " git checkout ", " Switch branches "),
    row("", "", ""),
    row("L", "| less", "", true),
    row("gco", "git commit"),
    row("g co", "x"),
    row("-x", "y"),
    row("gst", " "),
    row("", "orphan"),
  ]);
  assert.deepEqual(valid, [
    { name: "gco", expansion: "git checkout", description: "Switch branches", anywhere: false },
    { name: "L", expansion: "| less", description: "", anywhere: true },
  ]);
  assert.deepEqual(
    [...problems].map(([index, { field }]) => [index, field]),
    [
      [3, "name"],
      [4, "name"],
      [5, "name"],
      [6, "expansion"],
      [7, "name"],
    ],
  );
  assert.match(problems.get(3).message, /already/);
  assert.match(problems.get(5).message, /start with/);
  assert.match(problems.get(6).message, /“gst”/);
});
