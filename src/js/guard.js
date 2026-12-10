// Keeps a failure in one part of the page from taking the rest with it (REL-04): the smart
// command line runs each of its steps under a guard, and a step that throws falls back to the
// shell's own line editor rather than leaving keys going nowhere.

/**
 * Runs steps one at a time, each of them guarded. A step run while another runs is part of that
 * one, so a failure anywhere in it is caught once, where the outermost step began.
 */
export class Guard {
  #running = false;

  /** Whether a step, or the handling of one that failed, is under way. */
  get running() {
    return this.#running;
  }

  /**
   * Runs `act` and returns what it returns. Should it throw, `fail` gets what it threw and its
   * result is returned instead. `fail` runs as part of the step, so what it does is not guarded
   * again: should it throw too, that goes to the caller.
   */
  run(act, fail) {
    if (this.#running) return act();
    this.#running = true;
    let thrown;
    try {
      return act();
    } catch (error) {
      thrown = { error };
    } finally {
      this.#running = false;
    }
    this.#running = true;
    try {
      return fail(thrown.error);
    } finally {
      this.#running = false;
    }
  }
}

/**
 * A function that reports failures with `send(what, message, stack)`, at most `limit` of them,
 * so a failure that repeats on every key doesn't write a report for each. A report holds what
 * failed, the error's message and its stack: never what was being typed (REL-05).
 */
export function reporter(send, limit) {
  let sent = 0;
  return (what, error) => {
    if (sent >= limit) return false;
    sent++;
    const message = error instanceof Error ? `${error.name}: ${error.message}` : String(error);
    const stack = error instanceof Error ? (error.stack ?? "") : "";
    try {
      send(what, message, stack);
    } catch {
      // Reporting is a courtesy: it never fails what reported.
    }
    return true;
  };
}
