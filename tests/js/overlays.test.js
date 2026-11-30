import assert from "node:assert/strict";
import { test } from "node:test";

import { covers, placeOverlay } from "../../src/js/overlays.js";

test("an overlay never covers the edit rows, at any size", () => {
  for (const anchor of ["below", "top", "bottom", "corner"]) {
    for (let rows = 1; rows <= 16; rows++) {
      for (let editTop = 0; editTop < rows; editTop++) {
        // A long command may run on past the last row.
        for (let editBottom = editTop; editBottom < editTop + 4 && editBottom - editTop < rows - 1; editBottom++) {
          for (let height = 1; height <= 20; height++) {
            const placement = placeOverlay({ rows, editTop, editBottom, height, anchor });
            const where = `${anchor} rows=${rows} edit=${editTop}-${editBottom} height=${height}`;
            if (placement.hidden) {
              assert.equal(rows, 1, where);
              continue;
            }
            const last = editBottom - placement.shift;
            assert.ok(last >= 0 && last < rows, `last edit row out of view: ${where}`);
            if (anchor !== "corner") {
              for (let row = Math.max(0, editTop - placement.shift); row <= last; row++) {
                assert.ok(!covers(placement, row), `edit row ${row} covered: ${where}`);
              }
            }
            assert.ok(placement.top >= 0 && placement.top + placement.height <= rows, `off screen: ${where}`);
          }
        }
      }
    }
  }
});

test("the menu opens below the line and shifts content up only when short of room", () => {
  assert.deepEqual(placeOverlay({ rows: 24, editTop: 3, height: 5, anchor: "below" }), {
    top: 4,
    height: 5,
    shift: 0,
    edge: "below",
  });
  assert.deepEqual(placeOverlay({ rows: 24, editTop: 22, height: 5, anchor: "below" }), {
    top: 19,
    height: 5,
    shift: 4,
    edge: "below",
  });
});

test("a command over several rows keeps them all, and one past the bottom comes into view", () => {
  assert.deepEqual(placeOverlay({ rows: 24, editTop: 10, editBottom: 12, height: 5, anchor: "below" }), {
    top: 13,
    height: 5,
    shift: 0,
    edge: "below",
  });
  // Two rows run on past the last one: the content moves up by two, then by the menu's need.
  assert.deepEqual(placeOverlay({ rows: 24, editTop: 22, editBottom: 25, height: 3, anchor: "below" }), {
    top: 21,
    height: 3,
    shift: 5,
    edge: "below",
  });
  assert.equal(placeOverlay({ rows: 24, editTop: 22, editBottom: 25, height: 1, anchor: "corner" }).shift, 2);
});

test("an edge bar moves to the other edge to keep the edit rows visible", () => {
  assert.equal(placeOverlay({ rows: 24, editTop: 10, height: 1, anchor: "top" }).edge, "top");
  assert.equal(placeOverlay({ rows: 24, editTop: 0, height: 1, anchor: "top" }).edge, "bottom");
  assert.equal(placeOverlay({ rows: 24, editTop: 23, height: 1, anchor: "bottom" }).edge, "top");
  assert.equal(placeOverlay({ rows: 24, editTop: 21, editBottom: 23, height: 1, anchor: "bottom" }).edge, "top");
});

test("a corner badge sits bottom right unless the edit rows reach the last row", () => {
  assert.equal(placeOverlay({ rows: 24, editTop: 5, anchor: "corner" }).top, 23);
  assert.equal(placeOverlay({ rows: 24, editTop: 23, anchor: "corner" }).top, 0);
  assert.equal(placeOverlay({ rows: 24, editTop: 20, editBottom: 23, anchor: "corner" }).top, 0);
});
