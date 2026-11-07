import assert from "node:assert/strict";
import { test } from "node:test";

import {
  BUNDLED_FONT,
  FONT_DEFAULTS,
  familyOptions,
  featureSettings,
  fontChanged,
  fontFromFields,
  fontStack,
  formatFeatures,
  loadFont,
  needsSyntheticBold,
  parseFeatures,
} from "../../src/js/fonts.js";
import { FLAG, rowText, runPieces, splitRunsAt } from "../../src/js/terminal-view.js";

const run = (col, text, flags = 0) => [col, text, -1, -2, flags, -1];

test("the chosen family comes first, then the bundled font and the system's", () => {
  assert.equal(fontStack(BUNDLED_FONT), `"Cascadia Code", ui-monospace, Menlo, monospace`);
  assert.equal(fontStack(""), fontStack(BUNDLED_FONT), "an empty family is the bundled one");
  assert.equal(fontStack(" Menlo "), `"Menlo", "Cascadia Code", ui-monospace, Menlo, monospace`);
  assert.equal(
    fontStack('Odd "Font" \\ Name'),
    `"Odd \\"Font\\" \\\\ Name", "Cascadia Code", ui-monospace, Menlo, monospace`,
    "quotes and backslashes are escaped",
  );
});

test("font features become font-feature-settings (FNT-05)", () => {
  assert.equal(featureSettings({}), "normal");
  assert.equal(featureSettings({ ss01: true, calt: false }), `"ss01" 1, "calt" 0`);
  assert.equal(featureSettings({ toolong: true, ab: true, 'a"bc': true }), "normal", "only safe four-character tags");
});

test("the features field reads and writes tags, '-' turning one off", () => {
  assert.deepEqual(parseFeatures("ss01 zero, -calt +ss02 bad toolong"), {
    ss01: true,
    zero: true,
    calt: false,
    ss02: true,
  });
  assert.deepEqual(parseFeatures(""), {});
  assert.equal(formatFeatures({ ss01: true, calt: false }), "ss01 -calt");
  assert.deepEqual(parseFeatures(formatFeatures({ ss01: true, calt: false })), { ss01: true, calt: false });
});

test("the Font dialog's fields become a valid Font setting", () => {
  const fields = {
    family: "Menlo",
    size: "200",
    lineHeight: "1.234",
    ligatures: true,
    splitLigaturesAtCursor: false,
    features: "ss01",
  };
  assert.deepEqual(fontFromFields(fields, FONT_DEFAULTS), {
    family: "Menlo",
    size: 72,
    lineHeight: 1.25,
    ligatures: true,
    splitLigaturesAtCursor: false,
    features: { ss01: true },
  });
  const typing = fontFromFields({ ...fields, family: "", size: "", lineHeight: "1." }, FONT_DEFAULTS);
  assert.equal(typing.family, FONT_DEFAULTS.family, "half-typed fields keep the current value");
  assert.equal(typing.size, FONT_DEFAULTS.size);
  assert.equal(typing.lineHeight, 1);
});

test("only a change to the Font setting refits the window", () => {
  assert.equal(fontChanged(FONT_DEFAULTS, { ...FONT_DEFAULTS }), false);
  assert.equal(fontChanged(FONT_DEFAULTS, { ...FONT_DEFAULTS, lineHeight: 1.5 }), true);
  assert.equal(fontChanged(FONT_DEFAULTS, { ...FONT_DEFAULTS, features: { ss01: true } }), true);
});

test("the dialog offers the bundled font first and keeps a family that is gone", () => {
  const installed = [
    { name: "Andale Mono", bold: false, italic: false },
    { name: "Cascadia Code", bold: true, italic: true },
    { name: "Menlo", bold: true, italic: true },
  ];
  assert.deepEqual(
    familyOptions(installed, "Menlo").map((option) => option.value),
    ["Cascadia Code", "Andale Mono", "Menlo"],
  );
  assert.equal(familyOptions(installed, "Menlo")[0].label, "Cascadia Code (built in)");
  assert.deepEqual(familyOptions(installed, "Gone Mono").at(-1), {
    value: "Gone Mono",
    label: "Gone Mono (not installed)",
  });
});

test("bold is synthesized only for an installed family without a bold face (FNT-11)", () => {
  const installed = [
    { name: "Andale Mono", bold: false, italic: false },
    { name: "Menlo", bold: true, italic: true },
  ];
  assert.equal(needsSyntheticBold("Andale Mono", installed), true);
  assert.equal(needsSyntheticBold("Menlo", installed), false);
  assert.equal(needsSyntheticBold(BUNDLED_FONT, installed), false);
  assert.equal(needsSyntheticBold("Gone Mono", installed), false, "falls back to the bundled font");
});

test("loading the font never holds the window up for long", async () => {
  const loaded = [];
  await loadFont({ load: (font) => (loaded.push(font), Promise.resolve([])) }, `"Menlo"`, 13);
  assert.deepEqual(loaded, ['13px "Menlo"', 'bold 13px "Menlo"', 'italic 13px "Menlo"', 'italic bold 13px "Menlo"']);

  const started = Date.now();
  await loadFont({ load: () => new Promise(() => {}) }, `"Menlo"`, 13, 20);
  assert.ok(Date.now() - started < 1000, "gave up after the timeout");
  await loadFont(undefined, `"Menlo"`, 13);
});

test("the run under the cursor splits, so a ligature it is inside comes apart (FNT-08)", () => {
  const runs = [run(0, "x != y"), run(6, "中", FLAG.WIDE), run(8, "=>")];
  assert.deepEqual(splitRunsAt(runs, 2), [run(0, "x "), run(2, "!"), run(3, "= y"), runs[1], runs[2]]);
  assert.deepEqual(splitRunsAt(runs, 0), [run(0, "x"), run(1, " != y"), runs[1], runs[2]], "at the start");
  assert.deepEqual(splitRunsAt(runs, 9), [runs[0], runs[1], run(8, "="), run(9, ">")], "at the end");
  assert.equal(splitRunsAt(runs, 6), runs, "a wide character is left whole");
  assert.equal(splitRunsAt(runs, 20), runs, "a blank cell splits nothing");
  assert.equal(splitRunsAt(null, 0), null);
  assert.equal(rowText(splitRunsAt(runs, 2)), rowText(runs), "the text reads the same");
});

test("characters Twominal draws itself are cut out of a run (FNT-10)", () => {
  assert.deepEqual(runPieces(run(3, "ab")), [[3, "ab", false]]);
  assert.deepEqual(runPieces(run(0, "a ├──┤ b")), [
    [0, "a ", false],
    [2, "├──┤", true],
    [6, " b", false],
  ]);
  assert.deepEqual(runPieces(run(4, "")), [[4, "", true]], "a Powerline separator");
  assert.deepEqual(runPieces(run(4, "中", FLAG.WIDE)), [[4, "中", false]]);
  assert.deepEqual(runPieces(run(4, "é")), [[4, "é", false]], "a character with a mark");
});
