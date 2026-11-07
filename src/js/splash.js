// The splash screen (SPL). It covers the window in front at a cold start while the first shell
// starts underneath (SPL-03). The backend's init script shows the layer from the page's first
// frame, already in the effective theme (SPL-02). It closes when its entrance has played and the
// shell is ready, whichever is later, but after 2 s at most; any key or click closes it at once
// (SPL-04). Then it cross-fades into the terminal (SPL-05), or, with Animations off, gives way at
// once.

import { FADE_OUT, MOTION, play } from "./motion.js";

/** Timings in ms. The entrance in styles.css plays within ENTRANCE_MS (SPL-01). */
export const SPLASH = { ENTRANCE_MS: 800, MAX_MS: 2000, FADE_MS: 200 };

/**
 * When the splash closes, in ms since the page started. With reduced motion there is no
 * entrance to wait for, so it closes as soon as the shell is ready (SPL-06).
 *
 * @param {{motion: string, readyAt: number|null}} state `readyAt`: when the shell became ready
 *   or failed to start, or null while it is still starting.
 */
export function splashCloseTime({ motion, readyAt }) {
  const entrance = motion === "full" ? SPLASH.ENTRANCE_MS : 0;
  return Math.min(SPLASH.MAX_MS, Math.max(entrance, readyAt ?? Infinity));
}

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
  /**
   * @param {HTMLElement} element
   * @param {{motion: string}} options The effective motion: "full", "reduced" or "off".
   */
  constructor(element, { motion }) {
    this.element = element;
    this.motion = motion;
    this.readyAt = null;
    this.isOpen = true;
    this.timer = 0;
    /** Resolves once the splash has faded out. */
    this.closed = new Promise((resolve) => (this.resolveClosed = resolve));
    this.schedule();
  }

  /** The shell is ready, or failed to start: the splash may go once its entrance has played. */
  ready() {
    if (this.readyAt !== null) return;
    this.readyAt = performance.now();
    this.schedule();
  }

  /** Closes at once, for a key, a click or a menu action (SPL-04). */
  dismiss() {
    this.close();
  }

  schedule() {
    if (!this.isOpen) return;
    clearTimeout(this.timer);
    const delay = splashCloseTime(this) - performance.now();
    this.timer = setTimeout(() => this.close(), Math.max(0, delay));
  }

  /**
   * Cross-fades into the terminal underneath, which is already drawn (SPL-05). With Animations
   * off, or the window out of sight, it goes at once.
   */
  close() {
    if (!this.isOpen) return;
    this.isOpen = false;
    clearTimeout(this.timer);
    this.element.style.pointerEvents = "none";
    const finish = () => {
      this.element.remove();
      delete document.documentElement.dataset.splash;
      this.resolveClosed();
    };
    const fade = play(
      this.element,
      { full: FADE_OUT, reduced: FADE_OUT },
      { duration: SPLASH.FADE_MS, easing: MOTION.EASE_IN, fill: "forwards" },
    );
    if (fade) fade.finished.then(finish, finish);
    else finish();
  }
}
