import { describe, expect, it } from 'vitest';
import { failureOf, explain } from './failure';
import { matches } from './filter';
import { routeOf, signInAddress } from './routes';

const ID = '6b1f0c9e-2f4a-4c55-9a51-0a9d7e3b4c21';

describe('an address', () => {
  it('names a page, or none', () => {
    expect(routeOf('/')).toEqual({ page: 'projects' });
    expect(routeOf(`/projects/${ID}`)).toEqual({ page: 'project', id: ID });
    expect(routeOf('/account')).toEqual({ page: 'account' });
    expect(routeOf('/admin')).toEqual({ page: 'admin-people' });
    expect(routeOf('/admin/projects')).toEqual({ page: 'admin-projects' });
  });

  it('gives a project id to the API only when it is one', () => {
    for (const path of ['/projects/..', '/projects/%2e%2e', `/projects/${ID}/x`, '/projects/a?b', '/projects/', '/nothing']) {
      expect(routeOf(path), path).toEqual({ page: 'not-found' });
    }
  });

  it('brings a person back to where they were going', () => {
    expect(signInAddress('/')).toBe('/sign-in?to=%2F');
    expect(signInAddress(`/projects/${ID}`)).toBe(`/sign-in?to=%2Fprojects%2F${ID}`);
    // A second slash would be read as another server.
    expect(signInAddress('//elsewhere.example')).toBe('/sign-in?to=%2F');
  });
});

describe('a refusal of the server', () => {
  it('is told apart by its code', () => {
    expect(failureOf(401, 'unauthorized')).toEqual({ kind: 'signed-out' });
    expect(failureOf(403, 'forbidden')).toEqual({ kind: 'forbidden' });
    expect(failureOf(403, 'csrf_refused')).toEqual({ kind: 'stale' });
    expect(failureOf(404, 'not_found')).toEqual({ kind: 'not-found' });
    expect(failureOf(409, 'last_owner')).toEqual({ kind: 'last-owner' });
    expect(failureOf(409, 'has_owner')).toEqual({ kind: 'has-owner' });
    expect(failureOf(409, 'archived')).toEqual({ kind: 'archived' });
    expect(failureOf(409, 'limit_reached')).toEqual({ kind: 'conflict' });
    expect(failureOf(429, 'rate_limited', '90')).toEqual({ kind: 'rate-limited', wait: 90 });
    expect(failureOf(429, 'rate_limited', 'soon')).toEqual({ kind: 'rate-limited', wait: 60 });
    expect(failureOf(500, undefined)).toEqual({ kind: 'failed' });
  });

  it('is said in a sentence that says what to do', () => {
    expect(explain({ kind: 'rate-limited', wait: 90 })).toContain('2 minutes');
    expect(explain({ kind: 'rate-limited', wait: 20 })).toContain('une minute');
    expect(explain({ kind: 'last-owner' })).toContain('propriétaire');
  });
});

describe('a filter', () => {
  it('finds a name whatever its case and accents', () => {
    expect(matches('lea mar', 'Léa Martin')).toBe(true);
    expect(matches('  ', 'anything')).toBe(true);
    expect(matches('orbis', 'Léa Martin', 'lea@orbis.example')).toBe(true);
    expect(matches('zoé', 'Léa Martin', null)).toBe(false);
  });
});
