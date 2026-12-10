// Settings and Theme in a window (§6, ARC-06): the window's one copy of the settings, the effective
// appearance, the menu's shortcuts and the keyboard layout. The backend's store is the source of
// truth and publishes every change; this keeps the copy and tells each part of the page that
// watches a slice of it, which then does what the change asks. Nothing else in the page reads the
// published changes.
//
// Interface: createSettingsStore(init) → {settings, appearance, keymap, keyboardLayout, watch,
// update, connect}.

/** The backend's events, and the part of the state each one replaces with its payload. */
export const CHANGES = {
  "settings-changed": "settings",
  "appearance-changed": "appearance",
  "keymap-changed": "keymap",
  "keyboard-layout-changed": "keyboardLayout",
};

/**
 * @typedef {{settings: object, appearance: object, keymap: object[], keyboardLayout: object}} State
 */

/**
 * The store, seeded with the window's start-up values from the backend.
 *
 * @param {Partial<State>} init
 */
export function createSettingsStore(init) {
  /** @type {State} */
  let state = {
    settings: init.settings,
    appearance: init.appearance,
    keymap: init.keymap,
    keyboardLayout: init.keyboardLayout,
  };
  /** @type {Set<{select: (state: State) => unknown, fn: (next: any, previous: any) => void}>} */
  const watchers = new Set();

  return {
    get settings() {
      return state.settings;
    },
    get appearance() {
      return state.appearance;
    },
    /** The menu's shortcuts and the command line's keys, as rebound in Settings (SET-05). */
    get keymap() {
      return state.keymap;
    },
    /** What each key types on the user's keyboard layout, for Option as Meta (TERM-12). */
    get keyboardLayout() {
      return state.keyboardLayout;
    },

    /**
     * Calls `fn(next, previous)` whenever the slice `select` takes of the state changes, after
     * the whole state has, in the order the watches were made. Returns a function that stops it.
     *
     * @template T
     * @param {(state: State) => T} select
     * @param {(next: T, previous: T) => void} fn
     */
    watch(select, fn) {
      const watcher = { select, fn };
      watchers.add(watcher);
      return () => watchers.delete(watcher);
    },

    /** Replaces parts of the state, as a change published by the backend does. */
    update(changes) {
      const previous = state;
      state = { ...state, ...changes };
      for (const { select, fn } of [...watchers]) {
        const before = select(previous);
        const after = select(state);
        if (JSON.stringify(before) !== JSON.stringify(after)) fn(after, before);
      }
    },

    /**
     * Follows the backend's changes from now on, heard with `listen(event, handler)`, which is
     * given so this module reaches nothing itself.
     *
     * @param {(event: string, handler: (event: {payload: unknown}) => void) => unknown} listen
     */
    connect(listen) {
      for (const [event, part] of Object.entries(CHANGES)) {
        listen(event, (change) => this.update({ [part]: change.payload }));
      }
    },
  };
}
