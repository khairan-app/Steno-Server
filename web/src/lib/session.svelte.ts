// Who is signed in, and what the server calls itself.

import * as api from './api';

export const session = $state<{
  status: 'loading' | 'in' | 'out' | 'unreachable';
  me: api.Me | null;
  /** The session ended while the page was open: what is on it stays. */
  ended: boolean;
  /** The server's name: from outside, shown as text only. */
  server: string;
}>({ status: 'loading', me: null, ended: false, server: '' });

api.events.signedOut = () => {
  if (session.status === 'in') session.ended = true;
};

export async function start(): Promise<void> {
  session.status = 'loading';
  const answer = await api.me();
  if (answer.ok) {
    session.me = answer.data;
    session.status = 'in';
  } else {
    session.status = answer.failure.kind === 'signed-out' ? 'out' : 'unreachable';
  }
}

/** After signing in again elsewhere: the page goes on where it was, for the same person only. */
export async function recheck(): Promise<boolean> {
  const answer = await api.me();
  if (!answer.ok) return false;
  if (answer.data.id !== session.me?.id) location.reload();
  session.me = answer.data;
  session.ended = false;
  return true;
}

export async function signOut(): Promise<boolean> {
  const answer = await api.change('POST', '/web/api/sign-out', {});
  // A new load: nothing of this person stays in memory.
  if (answer.ok || answer.failure.kind === 'signed-out') location.assign('/');
  return answer.ok;
}

fetch('/api/v1/server', { credentials: 'same-origin' })
  .then((answer) => (answer.ok ? answer.json() : null))
  .then((server: { name?: unknown } | null) => {
    if (typeof server?.name === 'string') session.server = server.name;
  })
  // Without its name the pages still say what they are.
  .catch(() => {});
