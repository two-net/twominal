import assert from "node:assert/strict";
import { test } from "node:test";

import { LABEL_MAX, linkLabel, linkText } from "../../src/js/link-label.js";

const shown = (target) =>
  linkLabel(target)
    .map((part) => part.text ?? (part.hidden ? `[${part.hidden}]` : "…"))
    .join("");

test("a target is shown as it is", () => {
  assert.deepEqual(linkLabel("https://example.com/a?b#c"), [{ text: "https://example.com/a?b#c" }]);
  assert.deepEqual(linkLabel("/Users/me/notes.txt"), [{ text: "/Users/me/notes.txt" }]);
  assert.equal(shown("https://ünïcode.example/päth"), "https://ünïcode.example/päth");
});

test("characters that could hide or reorder the target are named instead (SEC-06)", () => {
  // A right-to-left override would show `https://example.com/gpj.exe` as `…/exe.jpg`.
  assert.deepEqual(linkLabel("https://example.com/‮gpj.exe"), [
    { text: "https://example.com/" },
    { hidden: "U+202E" },
    { text: "gpj.exe" },
  ]);
  assert.equal(shown("https://exa​mple.com/"), "https://exa[U+200B]mple.com/");
  assert.equal(shown("https://a.com x"), "https://a.com[U+2028]x");
  assert.equal(shown("https://a.com/ "), "https://a.com/[U+00A0]");
  // Look-alikes of ASCII punctuation, as in a host that imitates another.
  assert.equal(shown("https://my‐bank.com/"), "https://my[U+2010]bank.com/");
  // Control characters, C0, DEL and C1.
  assert.equal(shown("/tmp/a\x1b[2Jb\x7f\x85"), "/tmp/a[U+001B][2Jb[U+007F][U+0085]");
  // An emoji keeps its joiner.
  assert.equal(shown("/tmp/👩‍💻.txt"), "/tmp/👩‍💻.txt");
});

test("a long target loses its middle, never its scheme or host", () => {
  const path = `https://example.com/${"a".repeat(2000)}/end`;
  const label = shown(path);
  assert.ok(label.startsWith("https://example.com/aaa"), label);
  assert.ok(label.endsWith("aaa/end"), label);
  assert.ok(label.includes("…"));
  assert.ok(Array.from(label).length <= LABEL_MAX + 2, `${Array.from(label).length}`);

  // A long user name can't push the real host out of sight.
  const user = `https://accounts.example.com%2F${"x".repeat(2000)}@evil.test/login`;
  const shownUser = shown(user);
  assert.ok(shownUser.includes("@evil.test/login"), shownUser);
  assert.ok(shownUser.startsWith("https://accounts.example.com%2F"), shownUser);
  assert.ok(Array.from(shownUser).length < 200, shownUser);

  // A path, or a mail address, has its start and end shown.
  const long = `/tmp/${"b".repeat(1000)}.txt`;
  assert.ok(shown(long).startsWith("/tmp/bbb") && shown(long).endsWith("bbb.txt"));
  assert.equal(shown("x".repeat(LABEL_MAX)), "x".repeat(LABEL_MAX), "up to the limit, all of it");
});

test("VoiceOver hears the same label", () => {
  assert.equal(linkText("https://example.com/‮gpj.exe"), "https://example.com/ U+202E gpj.exe");
});
