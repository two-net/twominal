// Tabs (UI-02): the window's tab list and its tab bar. The window's frontend owns its tabs;
// each tab holds the id of its session.

import { FADE_IN, FADE_OUT, MOTION, play, whenFinished } from "./motion.js";
import { dragZone, insertionIndex } from "./tab-move.js";

export class TabModel {
  constructor() {
    this.tabs = [];
    this.activeId = null;
    this.nextId = 1;
  }

  get count() {
    return this.tabs.length;
  }

  get active() {
    return this.get(this.activeId);
  }

  get(id) {
    return this.tabs.find((tab) => tab.id === id) ?? null;
  }

  indexOf(id) {
    return this.tabs.findIndex((tab) => tab.id === id);
  }

  /** Adds a tab at the end, like other Mac apps, and makes it active. */
  add(data = {}) {
    const tab = { ...data, id: this.nextId++ };
    this.tabs.push(tab);
    this.activeId = tab.id;
    return tab;
  }

  /**
   * Inserts a tab at `index`, clamped to the ends, as a tab moved in from another window is
   * (USA-02). It becomes active only if no tab was.
   */
  insert(data, index) {
    const tab = { ...data, id: this.nextId++ };
    this.tabs.splice(Math.max(0, Math.min(this.count, index)), 0, tab);
    this.activeId ??= tab.id;
    return tab;
  }

  /** Removes a tab. If it was active, its right neighbour becomes active, or the left one. */
  close(id) {
    const index = this.indexOf(id);
    if (index < 0) return null;
    const [tab] = this.tabs.splice(index, 1);
    if (this.activeId === id) this.activeId = (this.tabs[index] ?? this.tabs[index - 1])?.id ?? null;
    return tab;
  }

  activate(id) {
    if (!this.get(id)) return false;
    this.activeId = id;
    return true;
  }

  /** Activates the tab at a 0-based position, if there is one. */
  activateIndex(index) {
    const tab = this.tabs[index];
    return tab ? this.activate(tab.id) : false;
  }

  /** Activates the next (+1) or previous (-1) tab, wrapping around. */
  cycle(delta) {
    if (this.count === 0) return false;
    const index = (this.indexOf(this.activeId) + delta + this.count) % this.count;
    return this.activateIndex(index);
  }

  /** Moves a tab to `index`, clamped to the ends. Returns whether anything moved. */
  move(id, index) {
    const from = this.indexOf(id);
    if (from < 0) return false;
    const to = Math.max(0, Math.min(this.count - 1, index));
    if (to === from) return false;
    const [tab] = this.tabs.splice(from, 1);
    this.tabs.splice(to, 0, tab);
    return true;
  }
}

/** The tab bar is hidden while the window has a single tab, unless the setting says otherwise. */
export function tabBarVisible(count, alwaysShow) {
  return Boolean(alwaysShow) || count > 1;
}

/** A closed tab drops away and fades; with reduced motion it only fades (ANI-01, ANI-05). */
const TAB_OUT = {
  full: [
    { opacity: 1, transform: "none" },
    { opacity: 0, transform: "translateY(6px)" },
  ],
  reduced: FADE_OUT,
};

export class TabBar {
  /**
   * @param {HTMLElement} nav
   * @param {TabModel} model
   * @param {{ onSelect(id: number): void, onClose(id: number): void, onNew(): void, onMove(id: number, index: number): void }} handlers
   */
  constructor(nav, model, handlers) {
    this.nav = nav;
    this.list = nav.querySelector(".tabs");
    this.model = model;
    this.handlers = handlers;
    this.elements = new Map();
    /** Closed tabs still fading out, and the slides of tabs moving to a new place. */
    this.ghosts = new Set();
    this.slides = new WeakMap();
    /** The tab held down to be dragged, from the press until it is let go: `{cancel}`. */
    this.drag = null;
    nav.querySelector(".new-tab").addEventListener("click", () => handlers.onNew());
    this.list.addEventListener("pointerdown", (event) => this.startDrag(event));
  }

  setVisible(visible) {
    this.nav.hidden = !visible;
  }

  /** Whether a tab is held down to be dragged, from the press until it is let go (USA-02). */
  get dragging() {
    return this.drag !== null;
  }

  /** Puts the tab being dragged back, as Esc does (USA-02). */
  cancelDrag() {
    this.drag?.cancel();
  }

  /**
   * Brings the bar up to date. New tabs fade in and closed ones fade out where they were. With
   * `flip`, or when tabs opened or closed, tabs that changed place slide there. The model is
   * already up to date: this only shows it, and a new render cuts short whatever the last one
   * started (ANI-04).
   */
  render({ flip = false } = {}) {
    const closed = [...this.elements.keys()].filter((id) => !this.model.get(id));
    const opened = this.model.tabs.some((tab) => !this.elements.has(tab.id));
    // Measured only when something moves, since titles render often.
    const before = flip || opened || closed.length > 0 ? this.positions() : null;
    this.clearGhosts();
    const seen = new Set();
    for (const tab of this.model.tabs) {
      let element = this.elements.get(tab.id);
      if (!element) {
        element = this.createTab(tab.id);
        this.elements.set(tab.id, element);
        if (!this.nav.hidden) element.classList.add("entering");
      }
      element.setAttribute("aria-selected", String(tab.id === this.model.activeId));
      // A bell rang while the tab was in the background (TERM-16); its shell has exited (TERM-14).
      element.classList.toggle("bell", Boolean(tab.bell));
      element.classList.toggle("exited", Boolean(tab.exited));
      element.querySelector(".title").textContent = tab.title;
      element.title = tab.exited ? `${tab.title} (exited)` : tab.title;
      element.style.transform = "";
      this.list.append(element);
      seen.add(tab.id);
    }
    for (const id of closed) {
      this.leave(this.elements.get(id), before.get(id));
      this.elements.delete(id);
    }
    if (before) this.slideFrom(before);
  }

  /** Where each tab is drawn in the page, in order: none is anywhere while the bar is hidden. */
  rects() {
    return this.model.tabs.map((tab) => {
      const rect = this.elements.get(tab.id)?.getBoundingClientRect();
      return rect ? { left: rect.left, width: rect.width } : { left: 0, width: 0 };
    });
  }

  /** Where each tab is drawn now, mid-slide included, relative to the list. */
  positions() {
    const origin = this.list.getBoundingClientRect().left;
    return new Map(
      [...this.elements].map(([id, element]) => {
        const rect = element.getBoundingClientRect();
        return [id, { left: rect.left - origin, width: rect.width }];
      }),
    );
  }

  /** Slides tabs from where they were drawn to their new places, from wherever they are now. */
  slideFrom(before) {
    const moving = [...this.elements].filter(([id]) => before.has(id));
    for (const [, element] of moving) this.slides.get(element)?.cancel();
    const origin = this.list.getBoundingClientRect().left;
    for (const [id, element] of moving) {
      const dx = before.get(id).left - (element.getBoundingClientRect().left - origin);
      if (Math.abs(dx) < 1) continue;
      const slide = play(
        element,
        { full: [{ transform: `translateX(${dx}px)` }, { transform: "none" }] },
        { duration: MOTION.ENTER_MS, easing: MOTION.EASE_OUT },
      );
      if (slide) this.slides.set(element, slide);
    }
  }

  /** Lets a closed tab fade out where it was, out of the way of the others. */
  leave(element, place) {
    if (this.nav.hidden || !place) {
      element.remove();
      return;
    }
    element.classList.remove("entering", "dragging");
    element.classList.add("ghost");
    element.setAttribute("aria-hidden", "true");
    element.removeAttribute("role");
    element.style.left = `${place.left}px`;
    element.style.width = `${place.width}px`;
    const fade = play(element, TAB_OUT, { duration: MOTION.LEAVE_MS, easing: MOTION.EASE_IN, fill: "forwards" });
    if (!fade) {
      element.remove();
      return;
    }
    this.ghosts.add(element);
    whenFinished(fade, () => {
      this.ghosts.delete(element);
      element.remove();
    });
  }

  /** Removes closed tabs still fading out. */
  clearGhosts() {
    for (const ghost of this.ghosts) {
      for (const animation of ghost.getAnimations()) animation.cancel();
      ghost.remove();
    }
    this.ghosts.clear();
  }

  createTab(id) {
    const element = document.createElement("div");
    element.className = "tab";
    element.setAttribute("role", "tab");
    element.dataset.id = String(id);
    element.addEventListener("animationend", () => element.classList.remove("entering"));

    const mark = document.createElement("span");
    mark.className = "mark";
    mark.setAttribute("aria-hidden", "true");
    const title = document.createElement("span");
    title.className = "title";
    const close = document.createElement("button");
    close.type = "button";
    close.className = "close";
    close.tabIndex = -1;
    close.setAttribute("aria-label", "Close tab");
    close.textContent = "×";
    close.addEventListener("click", () => this.handlers.onClose(id));

    element.append(mark, title, close);
    return element;
  }

  /**
   * Selects on press, like Safari's tabs. Dragged along the bar, the tab moves along it; dragged
   * off it, the tab goes to the window whose tab bar it is dropped on, or to a new window where
   * it is dropped (USA-02). Esc puts it back: the page's keys go through `cancelDrag`.
   */
  startDrag(event) {
    const element = event.target.closest(".tab");
    if (!element || event.button !== 0 || event.target.closest(".close")) return;
    const id = Number(element.dataset.id);
    this.handlers.onSelect(id);

    const startX = event.clientX;
    const rect = element.getBoundingClientRect();
    // Where the pointer holds the tab, so a new window opens with the tab under it.
    const held = { x: event.clientX - rect.left, y: event.clientY - rect.top };
    const pointerId = event.pointerId;
    let dragging = false;
    let out = false;
    let ghost = null;
    // The window whose tab bar is under the pointer, as last heard, and the pointer meanwhile.
    let over = null;
    let point = null;
    let asking = false;
    let frame = 0;
    let finished = false;
    element.setPointerCapture(pointerId);

    const ask = () => {
      frame = 0;
      if (asking || !point || !out) return;
      asking = true;
      const asked = point;
      Promise.resolve(this.handlers.onDragOver?.(asked))
        .then((found) => {
          if (!finished && point === asked) over = found ?? null;
        })
        .catch(() => {})
        .finally(() => {
          asking = false;
          if (!finished && point !== asked) frame ||= requestAnimationFrame(ask);
        });
    };
    const setOut = (now, moveEvent) => {
      if (now === out) return;
      out = now;
      element.classList.toggle("detached", out);
      if (out) {
        element.style.transform = "";
        ghost = element.cloneNode(true);
        ghost.classList.remove("dragging", "detached", "entering");
        ghost.classList.add("drag-ghost");
        ghost.removeAttribute("role");
        ghost.setAttribute("aria-hidden", "true");
        ghost.style.width = `${rect.width}px`;
        document.body.append(ghost);
      } else {
        ghost?.remove();
        ghost = null;
        over = null;
        this.handlers.onDragEnd?.();
      }
      if (moveEvent) move(moveEvent);
    };
    const move = (moveEvent) => {
      const dx = moveEvent.clientX - startX;
      const bar = this.nav.getBoundingClientRect();
      const dy = moveEvent.clientY < bar.top ? moveEvent.clientY - bar.top : Math.max(0, moveEvent.clientY - bar.bottom);
      if (!dragging && Math.abs(dx) < 4 && Math.abs(dy) < 4) return;
      dragging = true;
      element.classList.add("dragging");
      const offWindow = moveEvent.clientX < 0 || moveEvent.clientX > innerWidth;
      const leaving = offWindow || dragZone(dy) === "out";
      if (leaving !== out) return setOut(leaving, moveEvent);
      if (!out) {
        element.style.transform = `translateX(${dx}px)`;
        return;
      }
      ghost.style.transform = `translate(${moveEvent.clientX - held.x}px, ${moveEvent.clientY - held.y}px)`;
      point = { x: moveEvent.screenX, y: moveEvent.screenY };
      frame ||= requestAnimationFrame(ask);
    };
    const finish = () => {
      if (finished) return false;
      finished = true;
      if (this.drag?.cancel === cancel) this.drag = null;
      cancelAnimationFrame(frame);
      element.removeEventListener("pointermove", move);
      element.removeEventListener("pointerup", drop);
      element.removeEventListener("pointercancel", cancel);
      element.removeEventListener("lostpointercapture", cancel);
      if (element.hasPointerCapture?.(pointerId)) element.releasePointerCapture(pointerId);
      ghost?.remove();
      element.classList.remove("dragging", "detached");
      if (out) this.handlers.onDragEnd?.();
      return dragging;
    };
    const drop = (endEvent) => {
      const wasOut = out;
      const target = over;
      if (!finish()) return;
      if (!wasOut) {
        this.handlers.onMove(id, this.dropIndex(element, endEvent.clientX));
        this.render({ flip: true });
        return;
      }
      const list = this.list.getBoundingClientRect();
      const moved = this.handlers.onDragOut?.(id, {
        over: target,
        drop: { x: endEvent.screenX, y: endEvent.screenY },
        // In the new window, the tab is the first in its bar.
        grab: { x: list.left + held.x, y: list.top + held.y },
      });
      Promise.resolve(moved).then((went) => {
        if (!went) this.render({ flip: true });
      });
    };
    const cancel = () => {
      if (finish()) this.render({ flip: true });
    };
    element.addEventListener("pointermove", move);
    element.addEventListener("pointerup", drop);
    element.addEventListener("pointercancel", cancel);
    element.addEventListener("lostpointercapture", cancel);
    this.drag = { cancel };
  }

  /**
   * Shows where a tab dragged from another window would go, dropped at `x` (USA-02). A hidden bar
   * shows over the window meanwhile, so nothing below it moves.
   */
  showDrop(x) {
    if (this.nav.hidden) {
      this.nav.classList.add("drop-preview");
      this.nav.hidden = false;
    }
    let marker = this.nav.querySelector(".drop-marker");
    if (!marker) {
      marker = document.createElement("div");
      marker.className = "drop-marker";
      marker.setAttribute("aria-hidden", "true");
      this.list.append(marker);
      play(marker, { full: FADE_IN, reduced: FADE_IN }, { duration: MOTION.ENTER_MS, easing: MOTION.EASE_OUT });
    }
    const rects = this.rects();
    const index = insertionIndex(x, rects);
    const origin = this.list.getBoundingClientRect().left;
    const edge = index < rects.length ? rects[index].left : (rects.at(-1)?.left ?? origin) + (rects.at(-1)?.width ?? 0);
    marker.style.left = `${edge - origin}px`;
  }

  /** The drag left this window, or ended. */
  hideDrop() {
    this.nav.querySelector(".drop-marker")?.remove();
    if (this.nav.classList.contains("drop-preview")) {
      this.nav.classList.remove("drop-preview");
      this.nav.hidden = true;
    }
  }

  /** The index a dragged tab lands at: the number of other tabs whose centre it has passed. */
  dropIndex(dragged, x) {
    let index = 0;
    for (const other of this.list.children) {
      if (other === dragged || other.classList.contains("ghost")) continue;
      const rect = other.getBoundingClientRect();
      if (x > rect.left + rect.width / 2) index++;
    }
    return index;
  }
}
