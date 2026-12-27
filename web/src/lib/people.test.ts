import { afterEach, describe, expect, it } from 'vitest';
import { i18n } from '../from-app/i18n.svelte';
import { about, ordered, type Person } from './people';

const person = (name: string, more: Partial<Person> = {}): Person => ({
  id: name,
  name,
  email: null,
  role: 'member',
  closed: false,
  projects: 0,
  last_sign_in: '2026-03-03',
  computers: 0,
  browsers: 0,
  groups: [],
  ...more,
});

afterEach(() => (i18n.lang = 'fr'));

describe('the order of the people', () => {
  // By name, as the server gives them.
  const people = [
    person('Ada', { last_sign_in: '2026-05-01' }),
    person('Bruno', { closed: true, last_sign_in: '2025-01-01' }),
    person('Chloé', { last_sign_in: '2026-01-15', computers: 1 }),
    person('Dan', { last_sign_in: null }),
    person('Eve', { browsers: 2 }),
    person('Gone', { name: null, closed: true, last_sign_in: null }),
  ];
  const ids = (order: Parameters<typeof ordered>[1]) => ordered(people, order).map((p) => p.id);

  it('keeps the server’s by name', () => expect(ids('name')).toEqual(['Ada', 'Bruno', 'Chloé', 'Dan', 'Eve', 'Gone']));

  it('puts the oldest sign-in first, no sign-in before all, and closed accounts and erased names after', () =>
    expect(ids('oldest')).toEqual(['Dan', 'Chloé', 'Eve', 'Ada', 'Bruno', 'Gone']));

  it('puts those with something signed in first, each part by name', () =>
    expect(ids('connected')).toEqual(['Chloé', 'Eve', 'Ada', 'Bruno', 'Dan', 'Gone']));
});

describe('the line under a name', () => {
  it('says the day, what is signed in and the groups, without an hour', () => {
    i18n.lang = 'en';
    const said = about(person('Ada', { computers: 1, browsers: 2, groups: ['Design', 'Sales'] }));
    expect(said).toMatch(/^Last sign-in on .*2026.* · Signed in: 1 computer, 2 browsers · Groups: Design, Sales$/);
    expect(said).not.toMatch(/\d:\d/);
  });

  it('says so when the log holds no sign-in, or nothing is signed in', () => {
    i18n.lang = 'en';
    expect(about(person('Ada', { last_sign_in: null }))).toBe('No sign-in in the log · Nothing signed in');
  });

  it('says nothing is signed in of nobody whose account is closed, and nothing of an erased name', () => {
    i18n.lang = 'en';
    expect(about(person('Ada', { closed: true, last_sign_in: null }))).toBe('No sign-in in the log');
    expect(about(person('Ada', { name: null }))).toBe('');
  });
});
