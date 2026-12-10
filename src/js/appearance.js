// The effective appearance, resolved by Settings and Theme from the Theme setting and the OS
// (THM-01, SI-03, SI-04). Styles follow the attributes and colours set here, never the OS media
// queries, so a chosen theme and the Animations setting override the OS without touching the CSS
// rules.

const KEYS = ["theme", "motion", "contrast", "screenReader"];

/**
 * Sets `data-theme` ("dark" | "light"), `data-motion` ("full" | "reduced" | "off"), `data-contrast`
 * ("normal" | "more") and `data-screen-reader` ("on" | "off") on `root`, and each colour of the
 * theme as a custom property, e.g. `--term-bg`. The backend's init script does the same before
 * the page first draws.
 *
 * @param {{ dataset: Record<string, string>, style: CSSStyleDeclaration }} root
 * @param {{ theme: string, motion: string, contrast: string, colors: Record<string, string> }} appearance
 */
export function applyAppearance(root, appearance) {
  for (const key of KEYS) {
    if (typeof appearance?.[key] === "string") root.dataset[key] = appearance[key];
  }
  for (const [name, value] of Object.entries(appearance?.colors ?? {})) {
    root.style.setProperty(`--${name}`, value);
  }
}

/** Whether `appearance` would change how `root` looks, rather than only how it moves. */
function changesLook(root, appearance) {
  if (appearance?.theme !== root.dataset.theme || appearance?.contrast !== root.dataset.contrast) {
    return true;
  }
  return Object.entries(appearance?.colors ?? {}).some(
    ([name, value]) => root.style.getPropertyValue(`--${name}`) !== value,
  );
}

/**
 * Applies a new appearance. A new look cross-fades the whole window (THM-04); with reduced
 * motion or animations off, in a window out of sight (ANI-06), or in a webview that cannot
 * cross-fade, it switches at once. A cross-fade started during another cuts it short (ANI-04).
 * Running programs only see new colours, so nothing they draw is disturbed (THM-02).
 *
 * @param {{ dataset: Record<string, string>, style: CSSStyleDeclaration }} root
 * @param {{ theme: string, motion: string, contrast: string, colors: Record<string, string> }} appearance
 * @param {{ hidden?: boolean, startViewTransition?: (update: () => void) => unknown }} doc
 */
export function changeAppearance(root, appearance, doc) {
  const fade =
    appearance?.motion === "full" &&
    !doc?.hidden &&
    typeof doc?.startViewTransition === "function" &&
    changesLook(root, appearance);
  if (fade) doc.startViewTransition(() => applyAppearance(root, appearance));
  else applyAppearance(root, appearance);
}
