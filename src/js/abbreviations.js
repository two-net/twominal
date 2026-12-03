// Abbreviations (SCL-50 – SCL-52), as far as the page deals with them without the shell. Whether
// a word expands where it stands takes the shell's syntax, so the backend says (ARC-05). Here is
// only a quick look at whether a word could be one, so that most spaces ask nothing, and the
// checks of the Abbreviations dialog.
//
// This module is plain data and pure functions, tested without a window.

/** One word of letters, digits and `_.+,:@%-`, not starting with `-`, as settings.rs checks. */
const NAME = /^(?!-)[\p{Alphabetic}\p{N}_.+,:@%-]+$/u;

/** Whether `name` can name an abbreviation. */
export function validName(name) {
  return NAME.test(name);
}

/**
 * Whether the text before a Space just typed, `before`, ends with the name of one of
 * `abbreviations`: only then is it worth asking whether it expands.
 *
 * @param {string} before
 * @param {{name: string}[]} abbreviations
 */
export function mayExpand(before, abbreviations = []) {
  return abbreviations.some(({ name }) => Boolean(name) && before.endsWith(name));
}

/**
 * Checks the Abbreviations dialog's rows as typed. Returns the abbreviations to keep, trimmed, and
 * for each row with a problem, by its index, the field at fault and what is wrong. A blank row is
 * no problem; it is just left out. Of two rows with one name, the first is kept.
 *
 * @param {{name: string, expansion: string, description: string, anywhere: boolean}[]} rows
 * @returns {{valid: {name: string, expansion: string, description: string, anywhere: boolean}[], problems: Map<number, {field: "name" | "expansion", message: string}>}}
 */
export function checkAbbreviations(rows) {
  const valid = [];
  const problems = new Map();
  const names = new Set();
  rows.forEach((row, index) => {
    const name = row.name.trim();
    const expansion = row.expansion.trim();
    const description = row.description.trim();
    if (!name && !expansion && !description) return;
    let problem = null;
    if (!name) problem = { field: "name", message: "Give the abbreviation a name." };
    else if (!validName(name)) {
      problem = {
        field: "name",
        message: name.startsWith("-")
          ? "A name can’t start with “-”."
          : "A name is one word of letters, digits and _ . + , : @ % -",
      };
    } else if (names.has(name)) problem = { field: "name", message: `“${name}” is already an abbreviation.` };
    else if (!expansion) problem = { field: "expansion", message: `Say what “${name}” expands to.` };
    if (validName(name)) names.add(name);
    if (problem) problems.set(index, problem);
    else valid.push({ name, expansion, description, anywhere: Boolean(row.anywhere) });
  });
  return { valid, problems };
}
