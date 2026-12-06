import assert from "node:assert/strict";
import { test } from "node:test";

import { problemsNotice } from "../../src/js/notice.js";

test("the notice names each invalid setting and says the default stands in (AT-17)", () => {
  assert.equal(problemsNotice([]), null);
  assert.equal(problemsNotice(undefined), null);
  assert.deepEqual(problemsNotice([{ key: "text.font-size", message: "must be a whole number from 8 to 72" }]), {
    title: "A setting isn’t valid",
    lines: ["text.font-size must be a whole number from 8 to 72"],
    note: "Twominal uses its default until it’s fixed.",
    section: "text",
  });
});

test("many problems are counted, and the first three named", () => {
  const problems = ["a.one", "b.two", "c.three", "d.four", "e.five"].map((key) => ({ key, message: "isn’t a setting" }));
  const notice = problemsNotice(problems);
  assert.equal(notice.title, "5 settings aren’t valid");
  assert.deepEqual(notice.lines, ["a.one isn’t a setting", "b.two isn’t a setting", "c.three isn’t a setting", "and 2 more"]);
  assert.equal(notice.note, "Twominal uses their defaults until they’re fixed.");
  assert.equal(notice.section, "a");
});

test("a file that can't be read says why, and is fixed in the file", () => {
  const notice = problemsNotice([
    { key: "", message: "line 1, column 6: expected `]`. Twominal uses the defaults until it’s fixed." },
  ]);
  assert.equal(notice.title, "The settings file can’t be read");
  assert.deepEqual(notice.lines, ["line 1, column 6: expected `]`. Twominal uses the defaults until it’s fixed."]);
  assert.equal(notice.section, null, "Settings can't show what is wrong");
});
