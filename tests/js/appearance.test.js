import assert from "node:assert/strict";
import { test } from "node:test";

import { applyAppearance } from "../../src/js/appearance.js";

test("the effective appearance becomes data attributes on the root", () => {
  const root = { dataset: {} };
  applyAppearance(root, { theme: "light", motion: "reduced", contrast: "more" });
  assert.deepEqual(root.dataset, { theme: "light", motion: "reduced", contrast: "more" });

  applyAppearance(root, { theme: "dark", motion: "full", contrast: "normal" });
  assert.deepEqual(root.dataset, { theme: "dark", motion: "full", contrast: "normal" });
});

test("missing values leave the current attributes alone", () => {
  const root = { dataset: { theme: "dark", motion: "full", contrast: "normal" } };
  applyAppearance(root, { theme: "light" });
  assert.deepEqual(root.dataset, { theme: "light", motion: "full", contrast: "normal" });
  applyAppearance(root, undefined);
  assert.deepEqual(root.dataset, { theme: "light", motion: "full", contrast: "normal" });
});
