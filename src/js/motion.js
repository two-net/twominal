// Motion (§4.4 ANI): how long things take, how they ease, and how much may move.
//
// The level comes from Settings and Theme as the root's data-motion (appearance.js): "full"
// moves, "reduced" only fades (ANI-05), and "off" animates nothing. While the window can't be seen,
// nothing starts and running animations stop (ANI-06). Animation is presentation only: callers
// change state first and animate after, and a new change interrupts a running animation rather
// than waiting for it (ANI-04). Everything here animates opacity and transforms, which the
// compositor runs at the display's refresh rate (ANI-03).

/**
 * Durations in ms, within 100–300 ms (ANI-02), and easings: ease-out for things appearing,
 * ease-in for things leaving. styles.css has the same values as --motion-* and --ease-*.
 */
export const MOTION = {
  ENTER_MS: 160,
  LEAVE_MS: 120,
  MORPH_MS: 100,
  GLIDE_MS: 100,
  TRAIL_MS: 140,
  SETTLE_MS: 120,
  EASE_OUT: "cubic-bezier(0.2, 0.8, 0.2, 1)",
  EASE_IN: "cubic-bezier(0.4, 0, 1, 1)",
};

export const FADE_IN = [{ opacity: 0 }, { opacity: 1 }];
export const FADE_OUT = [{ opacity: 1 }, { opacity: 0 }];

/**
 * The effective motion level: "full", "reduced" or "off". The backend puts it on the root before
 * the page's first frame. Should it ever be missing, Reduce Motion still holds (USA-04): the OS's
 * setting, as the webview reports it, turns animation off.
 *
 * @param {{ dataset?: Record<string, string> }} [root]
 * @param {(query: string) => {matches: boolean}} [matchMedia]
 */
export function motionLevel(root = globalThis.document?.documentElement, matchMedia = globalThis.matchMedia) {
  const level = root?.dataset?.motion;
  if (level === "reduced" || level === "off" || level === "full") return level;
  return matchMedia?.("(prefers-reduced-motion: reduce)")?.matches ? "off" : "full";
}

/**
 * The keyframes an animation plays at `level`: its full keyframes, its reduced ones (a fade, or
 * nothing), or nothing at all when motion is off.
 *
 * @template T
 * @param {string} level
 * @param {{ full?: T | null, reduced?: T | null }} variants
 * @returns {T | null}
 */
export function keyframesFor(level, { full = null, reduced = null }) {
  if (level === "full") return full;
  if (level === "reduced") return reduced;
  return null;
}

/**
 * Plays the variant of an animation that the motion level allows. Returns null when nothing
 * plays: motion is off, the level has no variant, or the window can't be seen. The caller has
 * already put `element` in its end state, or does so at once when nothing plays.
 *
 * @param {Element} element
 * @param {{ full?: Keyframe[] | null, reduced?: Keyframe[] | null }} variants
 * @param {KeyframeAnimationOptions} timing
 * @returns {Animation | null}
 */
export function play(element, variants, timing) {
  const keyframes = keyframesFor(motionLevel(), variants);
  if (!keyframes || globalThis.document?.hidden || typeof element?.animate !== "function") return null;
  return element.animate(keyframes, timing);
}

/** Calls `done` once `animation` has played to its end, but not if it was cancelled. */
export function whenFinished(animation, done) {
  animation.finished.then(done, () => {});
}

/**
 * Brings animations that end to their end at once. Endless ones, such as the cursor blink, are
 * left to the styles, which pause them.
 *
 * @param {Iterable<{ effect?: { getTiming?: () => { iterations?: number } } | null, finish: () => void }>} animations
 */
export function finishFinite(animations) {
  for (const animation of animations) {
    if (animation.effect?.getTiming?.().iterations === Infinity) continue;
    try {
      animation.finish();
    } catch {
      // An animation with nothing to finish, e.g. one already cancelled.
    }
  }
}

/**
 * Pauses animation and the cursor blink while the window is hidden, minimised or fully covered,
 * which the webview reports as a hidden document (ANI-06). Sets the root's `data-hidden`, which
 * styles follow.
 *
 * @param {Document} doc
 */
export function watchVisibility(doc) {
  const update = () => {
    const root = doc.documentElement;
    if (doc.hidden) {
      root.dataset.hidden = "";
      finishFinite(doc.getAnimations?.() ?? []);
    } else {
      delete root.dataset.hidden;
    }
  };
  doc.addEventListener("visibilitychange", update);
  update();
}
