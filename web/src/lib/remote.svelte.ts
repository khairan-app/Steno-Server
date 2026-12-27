// What a page reads from the server: the data once there, or why not.

import { get } from './api';
import type { Failure } from './failure';

export class Remote<T> {
  data = $state.raw<T | null>(null);
  failure = $state.raw<Failure | null>(null);
  #path: string;
  #asked = 0;

  constructor(path: string) {
    this.#path = path;
    void this.load();
  }

  /** Reads again. What is shown stays until the answer is there. */
  async load(): Promise<void> {
    const asked = ++this.#asked;
    const answer = await get<T>(this.#path);
    // An answer that a later question has overtaken says nothing any more.
    if (asked !== this.#asked) return;
    if (answer.ok) {
      this.data = answer.data;
      this.failure = null;
    } else if (answer.failure.kind !== 'signed-out') {
      this.failure = answer.failure;
      // What may no longer be read is no longer shown.
      if (answer.failure.kind === 'not-found' || answer.failure.kind === 'forbidden') this.data = null;
    } else if (this.data === null) {
      this.failure = answer.failure;
    }
  }
}
