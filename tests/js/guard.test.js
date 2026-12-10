import assert from "node:assert/strict";
import { test } from "node:test";

import { Guard, reporter } from "../../src/js/guard.js";

test("a step that works returns what it returns, and nothing falls back", () => {
  const guard = new Guard();
  let failed = 0;
  assert.equal(guard.run(() => 42, () => failed++), 42);
  assert.equal(failed, 0);
  assert.equal(guard.running, false);
});

test("a step that throws falls back once, with what it threw", () => {
  const guard = new Guard();
  const thrown = new Error("broken");
  const seen = [];
  const result = guard.run(
    () => {
      throw thrown;
    },
    (error) => {
      seen.push(error);
      return "fell back";
    },
  );
  assert.equal(result, "fell back");
  assert.deepEqual(seen, [thrown]);
  assert.equal(guard.running, false, "ready for the next step");
  assert.equal(guard.run(() => "next", () => "no"), "next");
});

test("whatever is thrown counts, undefined too", () => {
  const guard = new Guard();
  const result = guard.run(
    () => {
      throw undefined;
    },
    (error) => ["fell back", error],
  );
  assert.deepEqual(result, ["fell back", undefined]);
});

test("a step inside another is part of it: its failure falls back where the outer one began", () => {
  const guard = new Guard();
  const fallbacks = [];
  const result = guard.run(
    () => {
      guard.run(
        () => {
          throw new Error("inner");
        },
        () => fallbacks.push("inner"),
      );
      return "not reached";
    },
    (error) => {
      fallbacks.push(`outer: ${error.message}`);
      return "outer fell back";
    },
  );
  assert.equal(result, "outer fell back");
  assert.deepEqual(fallbacks, ["outer: inner"]);
});

test("falling back is not guarded again: steps in it just run, and a failure in it goes to the caller", () => {
  const guard = new Guard();
  let insideRan = false;
  assert.throws(
    () =>
      guard.run(
        () => {
          throw new Error("first");
        },
        () => {
          assert.equal(guard.running, true);
          guard.run(
            () => (insideRan = true),
            () => assert.fail("not guarded"),
          );
          throw new Error("second");
        },
      ),
    /second/,
  );
  assert.equal(insideRan, true);
  assert.equal(guard.running, false, "a failure while falling back leaves the guard ready");
});

test("failures are reported up to a limit, with message and stack only", () => {
  const sent = [];
  const report = reporter((...args) => sent.push(args), 2);
  const error = new TypeError("x is not a function");
  assert.equal(report("the line", error), true);
  assert.equal(report("the line", "a string"), true);
  assert.equal(report("the line", error), false, "past the limit");
  assert.equal(sent.length, 2);
  assert.deepEqual(sent[0].slice(0, 2), ["the line", "TypeError: x is not a function"]);
  assert.match(sent[0][2], /guard\.test\.js/);
  assert.deepEqual(sent[1], ["the line", "a string", ""]);
});

test("a report that can't be sent fails nothing", () => {
  const report = reporter(() => {
    throw new Error("no backend");
  }, 10);
  assert.equal(report("the line", new Error("x")), true);
});
