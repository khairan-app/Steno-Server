// A person's actions asked for from another page than the log's: held in memory until the log's page
// asks for confirmation, and never in an address.

import type { Named } from './projects';

export const lookup = $state<{ person: Named | null }>({ person: null });
