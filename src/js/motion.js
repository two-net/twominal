// Motion (§4.4 ANI): how long things take, how they ease, and how much may move. Every animation
// runs on one clock, the document's timeline (§6): the styles' animations and transitions take
// their times from the tokens in styles.css, which are the values here, and those run from script
// go through `play`. Nothing waits on a timer for an animation to end.
//
// The level comes from Settings and Theme as the root's data-motion (appearance.js): "full"
// moves, "reduced" only fades (ANI-05), and "off" animates nothing. While the window can't be seen,
// nothing starts and running animations stop (ANI-06). Animation is presentation only: callers
// change state first and animate after, and a new change interrupts a running animation rather
// than waiting for it (ANI-04). Everything here animates opacity and transforms, which the
// compositor runs at the display's refresh rate (ANI-03).
//
// Interface: MOTION, FADE_IN, FADE_OUT, motionLevel, keyframesFor, play, whenFinished, entrance,
// now, changeAppearance, finishFinite, watchVisibility.

import { applyAppearance, changesLook } from "./appearance.js";

/**
 * Durations in ms, within 100–300 ms (ANI-02), and easings: ease-out for things appearing,
 * ease-in for things leaving. Delays, the cursor's blink and the splash's entrance have times of
 * their own. styles.css has each of them as a token: ENTER_MS is --motion-enter,
 * STARTING_DELAY_MS --motion-starting-delay, BLINK.CYCLE_MS --blink-cycle, SPLASH.LOGO_MS
 * --splash-logo, and so on; EASE_OUT is --ease-out.
 */
export const MOTION = {
  ENTER_MS: 160,
  LEAVE_MS: 120,
  MORPH_MS: 100,
  GLIDE_MS: 100,
  TRAIL_MS: 140,
  SETTLE_MS: 120,
  /** The visual bell's flash (TERM-16), and its flash without a fade, with Animations off. */
  BELL_MS: 180,
  FLASH_MS: 150,
  DIALOG_MS: 200,
  /** A new look cross-fades the window (THM-04, SPL-05). */
  CROSSFADE_MS: 250,
  /** "Starting shell…" fades in, after a wait, so a quick start never shows it (SPL-03). */
  STARTING_MS: 200,
  STARTING_DELAY_MS: 400,
  EASE_OUT: "cubic-bezier(0.2, 0.8, 0.2, 1)",
  EASE_IN: "cubic-bezier(0.4, 0, 1, 1)",
  /** The cursor's blink: fifty blinks of 1.1 s to an iteration (PERF-08), after a pause. */
  BLINK: { CYCLE_MS: 55_000, DELAY_MS: 500, WORDMARK_DELAY_MS: 600 },
  /**
   * The splash's own timing (SPL-01): the logo settles, the cursor types the name, the version
   * appears, all within 800 ms; then the cursor blinks. With reduced motion it only fades in,
   * and it fades out into the terminal (SPL-05).
   */
  SPLASH: {
    LOGO_MS: 300,
    TYPE_MS: 480,
    TYPE_DELAY_MS: 160,
    VERSION_MS: 300,
    VERSION_DELAY_MS: 400,
    CURSOR_DELAY_MS: 800,
    FADE_IN_MS: 150,
    FADE_OUT_MS: 200,
  },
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
 * The time on the clock every animation runs on, the document's timeline, in ms since the page
 * started: the time of the frame being drawn.
 */
export function now() {
  return globalThis.document?.timeline?.currentTime ?? performance.now();
}

/**
 * Resolves once `element`'s animations and those inside it have played, such as an entrance the
 * styles give it, or at once if there are none. Endless ones, such as a blink, are left out; one
 * cancelled counts as played.
 *
 * @param {{ getAnimations?: (options?: {subtree: boolean}) => Animation[] }} element
 */
export function entrance(element) {
  const finite = (element.getAnimations?.({ subtree: true }) ?? []).filter(
    (animation) => animation.effect?.getTiming?.().iterations !== Infinity,
  );
  return Promise.all(finite.map((animation) => animation.finished.catch(() => {}))).then(() => {});
}

/**
 * Applies a new appearance. A new look cross-fades the whole window (THM-04); at a motion level
 * other than full, in a window out of sight (ANI-06), or in a webview that cannot cross-fade, it
 * switches at once. The level is the one the appearance brings. A cross-fade started during
 * another cuts it short (ANI-04). Running programs only see new colours, so nothing they draw is
 * disturbed (THM-02).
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
