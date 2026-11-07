// The effective appearance, resolved by Settings and Theme from the settings and the OS (SI-03,
// SI-04). Styles follow the attributes set here, never the OS media queries, so a forced theme
// and the Animations setting can override the OS later without touching the CSS rules.

const KEYS = ["theme", "motion", "contrast"];

/**
 * Sets `data-theme` ("dark" | "light"), `data-motion` ("full" | "reduced") and `data-contrast`
 * ("normal" | "more") on `root`.
 *
 * @param {{ dataset: Record<string, string> }} root
 * @param {{ theme: string, motion: string, contrast: string }} appearance
 */
export function applyAppearance(root, appearance) {
  for (const key of KEYS) {
    if (typeof appearance?.[key] === "string") root.dataset[key] = appearance[key];
  }
}
