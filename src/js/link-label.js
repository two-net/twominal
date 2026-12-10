// What the link bubble shows of a link's real target (SEC-06): all of it, as it is, except what
// a reader couldn't see.

import { invisibleChars } from "./command-line.js";

/** The longest target shown whole. A longer one loses the middle of its path, never its scheme or host. */
export const LABEL_MAX = 500;
/** The most of a URL's host shown, past which a host is no real one. */
const HOST_MAX = 250;
/** The most of the user name before a URL's host shown, which a long one could hide the host behind. */
const USER_MAX = 40;

const ELIDED = Symbol("elided");
const CONTROL = /\p{Cc}/gu;
const URL_START = /^([a-z][a-z0-9+.-]*:\/\/)([^/?#]*)/i;

/**
 * The parts of `target` to show in the link bubble:
 * - `{ text }`, shown as it is;
 * - `{ hidden }`, a control character, or one a reader couldn't see or tell from another, such
 *   as a direction mark or a no-break space (SCL-24), named by its code point (`U+202E`) in its
 *   place, so none can hide, reorder or disguise the text around it;
 * - `{ elided: true }`, where the middle of a long target is left out.
 * A URL's scheme and host are always shown, so neither a long user name nor a long path can push
 * the real host out of sight.
 *
 * @param {string} target
 * @returns {({text: string} | {hidden: string} | {elided: true})[]}
 */
export function linkLabel(target) {
  return shorten(target).flatMap((piece) => (piece === ELIDED ? [{ elided: true }] : reveal(piece)));
}

/** The label as plain text, for VoiceOver to read. */
export function linkText(target) {
  return linkLabel(target)
    .map((part) => part.text ?? (part.hidden ? ` ${part.hidden} ` : " … "))
    .join("");
}

/** `target` in pieces of text and `ELIDED`, at most `LABEL_MAX` characters of text or so. */
function shorten(target) {
  const chars = Array.from(target);
  if (chars.length <= LABEL_MAX) return [target];
  const pieces = [];
  let rest = chars;
  const url = URL_START.exec(target);
  if (url) {
    const [start, scheme, authority] = url;
    const at = authority.lastIndexOf("@") + 1;
    pieces.push(scheme, ...middle(Array.from(authority.slice(0, at)), USER_MAX));
    pieces.push(...middle(Array.from(authority.slice(at)), HOST_MAX));
    rest = chars.slice(Array.from(start).length);
  }
  const shown = pieces.reduce((sum, piece) => sum + (piece === ELIDED ? 1 : Array.from(piece).length), 0);
  pieces.push(...middle(rest, Math.max(LABEL_MAX - shown, 150)));
  return pieces.filter((piece) => piece !== "");
}

/** `chars` as text, its middle left out when there are more than `max`: its start, and its end. */
function middle(chars, max) {
  if (chars.length <= max) return [chars.join("")];
  const end = Math.floor(max / 3);
  return [chars.slice(0, max - end).join(""), ELIDED, chars.slice(-end).join("")];
}

/** `text` with each character a reader couldn't see named instead. */
function reveal(text) {
  const hidden = [...invisibleChars(text), ...[...text.matchAll(CONTROL)].map((match) => [match.index, 1])];
  hidden.sort((a, b) => a[0] - b[0]);
  const parts = [];
  let at = 0;
  for (const [index, length] of hidden) {
    if (index < at) continue;
    if (index > at) parts.push({ text: text.slice(at, index) });
    parts.push({ hidden: codePoint(text.slice(index, index + length)) });
    at = index + length;
  }
  if (at < text.length) parts.push({ text: text.slice(at) });
  return parts;
}

const codePoint = (char) => `U+${char.codePointAt(0).toString(16).toUpperCase().padStart(4, "0")}`;
