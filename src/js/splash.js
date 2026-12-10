// The splash screen (SPL). It covers the window in front at a cold start while the first shell
// starts underneath (SPL-03). The backend's init script shows the layer from the page's first
// frame, already in the effective theme (SPL-02). It closes when its entrance has played and the
// shell is ready, whichever is later, but after 2 s at most; any key or click closes it at once
// (SPL-04). Then it cross-fades into the terminal (SPL-05), or, with Animations off, gives way at
// once. The entrance is the styles' own, played on the document's timeline as every animation is
// (motion.js); the splash only waits for it to end.
//
// Interface: SPLASH, splashKey, Splash.

import { FADE_OUT, MOTION, entrance, motionLevel, now, play } from "./motion.js";

/** The longest the splash stays, in ms since the page started (SPL-03): a deadline, not an animation. */
export const SPLASH = { MAX_MS: 2000 };

/**
 * What a key pressed over the splash does besides closing it: Esc only closes it; every other
 * key goes on to the shell (SPL-04). An input method's Esc stays with the input method.
 *
 * @param {{key: string, isComposing?: boolean}} event
 * @returns {"swallow" | "deliver"}
 */
export function splashKey(event) {
  return event.key === "Escape" && !event.isComposing ? "swallow" : "deliver";
}

export class Splash {
  /** @param {HTMLElement} element */
  constructor(element) {
    this.element = element;
    this.isOpen = true;
    this.isReady = false;
    /** Resolves once the splash has faded out. */
    this.closed = new Promise((resolve) => (this.resolveClosed = resolve));
    // A shell still starting then gets the window, which says so (SPL-03).
    this.deadline = setTimeout(() => this.close(), Math.max(0, SPLASH.MAX_MS - now()));
  }

  /**
   * The shell is ready, or failed to start: the splash goes once its entrance has played. With
   * reduced motion or none, the entrance is a fade at most, which isn't waited for (SPL-06).
   */
  ready() {
    if (this.isReady) return;
    this.isReady = true;
    const played = motionLevel() === "full" ? entrance(this.element) : Promise.resolve();
    played.then(() => this.close());
  }

  /** Closes at once, for a key, a click or a menu action (SPL-04). */
  dismiss() {
    this.close();
  }

  /**
   * Cross-fades into the terminal underneath, which is already drawn (SPL-05). With Animations
   * off, or the window out of sight, it goes at once.
   */
  close() {
    if (!this.isOpen) return;
    this.isOpen = false;
    clearTimeout(this.deadline);
    this.element.style.pointerEvents = "none";
    const finish = () => {
      this.element.remove();
      delete document.documentElement.dataset.splash;
      this.resolveClosed();
    };
    const fade = play(
      this.element,
      { full: FADE_OUT, reduced: FADE_OUT },
      { duration: MOTION.SPLASH.FADE_OUT_MS, easing: MOTION.EASE_IN, fill: "forwards" },
    );
    if (fade) fade.finished.then(finish, finish);
    else finish();
  }
}
