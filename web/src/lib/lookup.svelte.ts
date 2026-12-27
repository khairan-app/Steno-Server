// A person's actions asked for from another page than the log's: held in memory until the log's page
// asks for confirmation, and never in an address.

import type { Who } from './projects';

/** `kind`: the events a link of another page asks the log for. */
export const lookup = $state<{ person: Who | null; kind: string }>({ person: null, kind: '' });
