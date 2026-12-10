import assert from "node:assert/strict";
import { mock, test } from "node:test";

import {
  ANNOUNCEMENT_MS,
  Announcer,
  announcementText,
  charAt,
  clipRuns,
  copyAnnouncement,
  EchoBuffer,
  MAX_WAIT_MS,
  newLines,
  PAUSE_MS,
  Pacer,
  screenRow,
  wordAt,
} from "../../src/js/screen-reader.js";
import { FLAG } from "../../src/js/terminal-view.js";

const run = (col, text, flags = 0) => [col, text, -1, -2, flags];
const texts = (lines) => lines.map((line) => line.text);

test("a row reads as its text, the command line's typing in place of what it covers", () => {
  assert.deepEqual(screenRow([run(0, "$ ls"), run(10, "x")]), { text: "$ ls      x", suggestion: "" });
  // The shell's prompt, then the typed command over the empty line, its suggestion apart, and a
  // right prompt the text hasn't reached.
  const row = [run(0, "~ $ "), run(30, "10:42")];
  const line = { start: 4, end: 14, runs: [run(4, "git ch"), run(10, "eckout", FLAG.SUGGESTION)] };
  assert.deepEqual(screenRow(row, line), { text: "~ $ git ch                    10:42", suggestion: "eckout" });
  const covered = { start: 4, end: 40, runs: [run(4, "echo")] };
  assert.equal(screenRow(row, covered).text, "~ $ echo", "a right prompt the text reached is gone");
});

test("runs are cut at cells, wide characters kept whole", () => {
  assert.deepEqual(clipRuns([run(0, "abcdef")], 2, 4), [run(2, "cd")]);
  assert.deepEqual(clipRuns([run(0, "ab"), run(2, "界", FLAG.WIDE), run(4, "c")], 3, 5), [run(4, "c")]);
  assert.deepEqual(clipRuns([run(0, "ab"), run(2, "界", FLAG.WIDE)], 2), [run(2, "界", FLAG.WIDE)]);
});

test("output that scrolled is new where it came in", () => {
  const before = ["one", "two", "$ ls"];
  const after = ["$ ls", "a.txt  b.txt", "$"];
  assert.deepEqual(texts(newLines(before, after)), ["a.txt  b.txt", "$"]);
});

test("a prompt's echoed command is what it gained, and the files and prompt after it", () => {
  const before = ["old", "$", ""];
  const after = ["old", "$ ls", "a.txt", "$"].slice(1);
  // One line scrolled away: "$" grew into "$ ls", the rest came in.
  assert.deepEqual(texts(newLines(["old", "$", ""], ["old", "$ ls", "a.txt"])), [" ls", "a.txt"]);
  assert.deepEqual(texts(newLines(before, after)), [" ls", "a.txt", "$"]);
});

test("a cleared screen with new text reads all of it", () => {
  const lines = newLines(["$ make", "cc -o x x.c", "$"], ["Welcome", "", "Press a key"]);
  assert.deepEqual(texts(lines), ["Welcome", "Press a key"]);
});

test("repeated lines shift by the least that lines them up", () => {
  const before = ["y", "y", "y", "y"];
  const after = ["y", "y", "y", "y"];
  assert.deepEqual(newLines(before, after), [], "a screen that looks the same has nothing new");
  assert.deepEqual(texts(newLines(["a", "y", "y", ""], ["y", "y", "y", ""])), ["y"]);
});

test("a line that grew says what it gained; one rewritten is marked; one that shrank says nothing", () => {
  assert.deepEqual(newLines(["Loading"], ["Loading..."]), [{ text: "...", row: 0, rewritten: false }]);
  assert.deepEqual(newLines(["", "40% [====  ]"], ["", "50% [===== ]"]), [{ text: "50% [===== ]", row: 1, rewritten: true }]);
  assert.deepEqual(newLines(["abc def"], ["abc"]), []);
  assert.deepEqual(newLines(["abc"], [""]), []);
});

test("while typing, the cursor's row says only what came before the cursor", () => {
  // A line editor inserting "x" in the middle moves the rest to the right.
  const lines = newLines(["$ ab"], ["$ axb"], { cursor: [0, 4], typing: true });
  assert.deepEqual(texts(lines), []);
  assert.deepEqual(texts(newLines(["$ ab"], ["$ abc"], { cursor: [0, 5], typing: true })), ["c"]);
});

test("the echo of what was typed isn't read back", () => {
  let now = 0;
  const echo = new EchoBuffer(() => now);
  echo.add("ls\r");
  assert.equal(echo.consume(" ls"), "");
  assert.equal(echo.empty, true);
  echo.add("abc");
  assert.equal(echo.consume("ab"), "");
  assert.equal(echo.consume("cX"), "X", "output after the echo is read");
  echo.add("cat");
  assert.equal(echo.consume("dog"), "dog", "output that isn't the echo is read whole");
  now = 2500;
  assert.equal(echo.consume("cat"), "cat", "an echo that never came is forgotten");
});

test("output is said after a pause, or after a second, whichever is first", () => {
  const pacer = new Pacer();
  const at = (text, rewritten = false, row = 0) => [{ text, row, rewritten }];
  pacer.add(at("one"), 0);
  assert.equal(pacer.due(), PAUSE_MS);
  assert.equal(pacer.take(PAUSE_MS - 1), null);
  assert.equal(pacer.take(PAUSE_MS), "one");
  assert.equal(pacer.due(), null);

  // Steady output, every 50 ms: said once a second.
  for (let t = 1000; t < 2000; t += 50) pacer.add(at(`line ${t}`), t);
  assert.equal(pacer.due(), 1000 + MAX_WAIT_MS);
  const said = pacer.take(2000);
  assert.match(said, /^10 more lines\.\nline 1500/);
  assert.equal(said.split("\n").length, 11);
});

test("streaming output says it continues, once, then its last lines at a pause", () => {
  const pacer = new Pacer();
  const said = [];
  let t = 0;
  for (; t < 6000; t += 20) {
    pacer.add([{ text: `y ${t}`, row: 0, rewritten: false }], t);
    const text = pacer.take(t);
    if (text) said.push(text);
  }
  assert.equal(said.length, 4, said.join(" | "));
  assert.equal(said[3], "Output continuing.");
  const last = pacer.take(t - 20 + PAUSE_MS);
  assert.match(last, /y 5980$/, "the last lines once it pauses");
  assert.equal(pacer.streaming, false);
});

test("a progress bar is read only once it stops", () => {
  const pacer = new Pacer();
  for (let t = 0; t < 3000; t += 50) {
    pacer.add([{ text: `${t / 30}%`, row: 2, rewritten: true }], t);
    assert.equal(pacer.take(t), null);
  }
  assert.equal(pacer.take(2950 + PAUSE_MS), "98.33333333333333%");
});

test("announcements keep to ten lines and a thousand characters", () => {
  assert.equal(announcementText(["a", "b"]), "a\nb");
  const long = "x".repeat(600);
  assert.equal(announcementText([long, long]), `1 more line.\n${long}`);
  assert.equal(announcementText(["y".repeat(1500)]).length, 1000);
});

test("copy mode reads the line it moves to, the word or the character along one", () => {
  const rows = [[run(0, "first line")], [run(0, "git commit -m fix")], []];
  const move = (key, from, to, scrolled = false) => copyAnnouncement({ key, from, to, scrolled, rows });
  assert.equal(move("k", [1, 0], [0, 0]), "first line");
  assert.equal(move("j", [1, 0], [2, 0]), "blank");
  assert.equal(move("w", [1, 0], [1, 4]), "commit");
  assert.equal(move("l", [1, 4], [1, 5]), "o");
  assert.equal(move("l", [1, 2], [1, 3]), "space");
  assert.equal(move("$", [1, 0], [1, 16]), "x");
  assert.equal(move("n", [1, 0], [1, 7]), "git commit -m fix", "a search reads the line");
  assert.equal(move("l", [1, 3], [1, 3], true), "git commit -m fix", "a scroll reads the line");
  assert.equal(move("l", [1, 16], [1, 16]), null, "a key that didn't move says nothing");
  assert.equal(charAt([run(0, "ab")], 5), "blank");
  assert.equal(wordAt([run(0, "a  bc")], 1), "space");
});

test("announcements are added, the last three kept, and gone once said (USA-05)", () => {
  mock.timers.enable({ apis: ["setTimeout"] });
  try {
    const region = {
      children: [],
      get childElementCount() {
        return this.children.length;
      },
      get firstElementChild() {
        const child = this.children[0];
        return child && { remove: () => region.children.shift() };
      },
      append(child) {
        this.children.push(child);
      },
      replaceChildren() {
        this.children = [];
      },
    };
    region.ownerDocument = { createElement: () => ({ textContent: "" }) };
    const announcer = new Announcer(region);
    for (const text of ["one", "two", "", "two", "three"]) announcer.say(text);
    // A repeated text is a new addition, so it is said again; nothing is said for nothing.
    assert.deepEqual(region.children.map((child) => child.textContent), ["two", "two", "three"]);
    mock.timers.tick(ANNOUNCEMENT_MS - 1);
    announcer.say("four");
    mock.timers.tick(ANNOUNCEMENT_MS - 1);
    assert.equal(region.childElementCount, 3, "kept while announcements keep coming");
    mock.timers.tick(1);
    assert.equal(region.childElementCount, 0);
  } finally {
    mock.timers.reset();
  }
});
