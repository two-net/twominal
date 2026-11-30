import assert from "node:assert/strict";
import { test } from "node:test";

import { charWidth } from "../../src/js/cell-width.js";

// The whole table is checked against the Terminal Core in Rust (term_core/cell_widths.rs).
test("characters take the cells the terminal gives them", () => {
  const width = (text) => [...text].map((char) => charWidth(char.codePointAt(0)));
  assert.deepEqual(width("a~ é"), [1, 1, 1, 1]);
  assert.deepEqual(width("世界한글ｶ"), [2, 2, 2, 2, 1]);
  assert.deepEqual(width("👋🏽"), [2, 2]);
  assert.deepEqual(width("é‍️"), [1, 0, 0, 0]);
  assert.deepEqual(width("\x00\x1b\x7f\x9b"), [-1, -1, -1, -1]);
});
