// Every action, from the menu or the tab bar, is decided here: one place maps an action id to
// what the window does.

/**
 * The tab a Go to Tab action picks, as an index for `Array.prototype.at`: ⌘1 to ⌘8 the first eight,
 * and ⌘9 the last, however many there are, as in Safari (USA-02). Null for any other action.
 *
 * @param {string} id
 * @returns {number | null}
 */
export function tabIndexFor(id) {
  const number = /^select-tab-([1-9])$/.exec(id)?.[1];
  if (!number) return null;
  return number === "9" ? -1 : Number(number) - 1;
}

/**
 * @param {Record<string, () => void> & { selectTab(index: number): void }} handlers `selectTab`
 *   takes an index as `Array.prototype.at` does, -1 being the last tab
 * @returns {(id: string) => void}
 */
export function createActionRouter(handlers) {
  return function runAction(id) {
    const index = tabIndexFor(id);
    if (index !== null) return handlers.selectTab(index);
    const handler = Object.hasOwn(handlers, id) ? handlers[id] : null;
    if (handler) handler();
    else console.warn(`Unknown action: ${id}`);
  };
}
