// The server's own API, under the session's cookie. The token that a change needs is kept here, in
// memory only: never stored, logged or put in an address.

import { failureOf, type Failure } from './failure';

export type Answer<T> = { ok: true; data: T } | { ok: false; failure: Failure };

export interface Me {
  id: string;
  name: string;
  role: 'member' | 'admin';
  can_create_projects: boolean;
  notice_read: boolean;
  csrf_token: string;
}

let csrf = '';
let mine = '';

/** For the one form that sends itself, the download of the log. */
export const token = () => csrf;

/** What the session does when the server says it is over. */
export const events = { signedOut: () => {} };

async function send<T>(method: string, path: string, body?: unknown): Promise<Answer<T>> {
  const headers: Record<string, string> = {};
  if (method !== 'GET') headers['X-CSRF-Token'] = csrf;
  if (body !== undefined) headers['Content-Type'] = 'application/json';
  try {
    const answer = await fetch(path, { method, headers, body: body === undefined ? undefined : JSON.stringify(body), credentials: 'same-origin' });
    if (answer.ok) return { ok: true, data: (answer.status === 204 ? undefined : await answer.json()) as T };
    const said = (await answer.json().catch(() => null)) as { error?: { code?: string } } | null;
    return { ok: false, failure: failureOf(answer.status, said?.error?.code, answer.headers.get('Retry-After')) };
  } catch {
    return { ok: false, failure: { kind: 'failed' } };
  }
}

export async function me(): Promise<Answer<Me>> {
  const answer = await send<Me>('GET', '/web/api/me');
  if (answer.ok) ({ csrf_token: csrf, id: mine } = answer.data);
  return answer;
}

export async function get<T>(path: string): Promise<Answer<T>> {
  const answer = await send<T>('GET', path);
  if (!answer.ok && answer.failure.kind === 'signed-out') events.signedOut();
  return answer;
}

/**
 * A change. One sent with the token of an earlier sign-in of the same person is sent again; when
 * somebody else has signed in since, the page is read again, as theirs.
 */
export async function change<T = undefined>(method: 'POST' | 'PUT' | 'PATCH' | 'DELETE', path: string, body?: unknown): Promise<Answer<T>> {
  let answer = await send<T>(method, path, body);
  if (!answer.ok && answer.failure.kind === 'stale') {
    const before = mine;
    if ((await me()).ok) {
      if (mine === before) answer = await send<T>(method, path, body);
      else location.reload();
    }
  }
  if (!answer.ok && answer.failure.kind === 'signed-out') events.signedOut();
  return answer;
}
