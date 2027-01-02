import { readFileSync } from 'node:fs';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import { i18n } from '../from-app/i18n.svelte';
import { dayBounds, KINDS, sentence, UNKNOWN, type LogEvent } from './log';

// The server's closed lists, read where they are written: a new action or kind fails here until the
// pages can say it.
const server = readFileSync(new URL('../../../crates/khairan-server-store/src/audit.rs', import.meta.url), 'utf8');
const listed = (pattern: RegExp) => [...server.matchAll(pattern)].map((found) => found[1]);
const ACTIONS = listed(/^ {4}[A-Z]\w+ "([a-z_]+)" [A-Z]\w+,$/gm);
const SERVER_KINDS = listed(/Self::\w+ => "([a-z_]+)",\n/g).filter((name) => !['app', 'web', 'mcp', 'ai', 'admin'].includes(name));

const bruno = { id: '11111111-0000-4000-8000-000000000000', name: 'Bruno Petit' };
const emma = { id: '22222222-0000-4000-8000-000000000000', name: 'Emma Leroy' };
const event = (action: string, more: Partial<LogEvent> = {}): LogEvent => ({
  at: '2027-03-28T10:00:00Z',
  action,
  interface: 'web',
  by_administrator: false,
  by: bruno,
  person: emma,
  role: 'reader',
  project: null,
  meeting: null,
  other_meeting: null,
  deleted_up_to: 12,
  backup_at: '2027-03-01T08:00:00Z',
  group: { id: '44444444-0000-4000-8000-000000000000', name: 'Engineers' },
  source: 'sign_in',
  ends_at: '2027-04-01T22:00:00Z',
  policy: 'sign_in_days',
  policy_was: '7',
  policy_now: '30',
  ...more,
});

describe('the audit log, said', () => {
  it('has the server’s kinds, all of them', () => {
    expect(SERVER_KINDS.length).toBeGreaterThan(5);
    expect(KINDS).toEqual(SERVER_KINDS);
  });

  it('has a sentence for every action of the server, in French and in English', () => {
    expect(ACTIONS.length).toBeGreaterThan(25);
    try {
      for (const lang of ['fr', 'en'] as const) {
        i18n.lang = lang;
        for (const action of ACTIONS) {
          const said = sentence(event(action));
          expect(said, action).not.toBe(sentence(event('not_an_action')));
          expect(said, action).not.toMatch(/[{}_]/);
        }
      }
    } finally {
      i18n.lang = 'fr';
    }
  });

  it('never shows the name of an action it does not know', () => {
    expect(sentence(event('something_new'))).toBe(UNKNOWN());
    expect(UNKNOWN()).not.toContain('something');
  });

  it('says somebody who is gone by the start of their id', () => {
    const gone = { id: '33333333-0000-4000-8000-000000000000', name: '' };
    expect(sentence(event('account_closed', { by: gone }))).toContain('33333333');
    expect(sentence(event('events_deleted', { by: null, interface: 'admin' }))).toContain('12');
    expect(sentence(event('administrator_bootstrapped', { by: null, interface: 'admin' }))).toMatch(/^L’opérateur/);
  });

  it('says every rule the server keeps, and what it was', () => {
    const rules = readFileSync(new URL('../../../crates/khairan-server-store/src/policy.rs', import.meta.url), 'utf8');
    const named = [...new Set([...rules.matchAll(/(?:plain|listed)\(\s*"([a-z_]+)"/g)].map((found) => found[1]))];
    expect(named).toHaveLength(12);
    const said = (policy: string, policy_was: string, policy_now: string) =>
      sentence(event('policy_changed', { by: null, interface: 'admin', policy, policy_was, policy_now }));
    for (const rule of named) expect(said(rule, '7', '30'), rule).not.toBe(said('not_a_rule', '7', '30'));
    for (const rule of ['max_project_bytes', 'max_person_bytes', 'max_server_bytes']) {
      expect(said(rule, 'none', '2147483648').replace(/\s/g, ' '), rule).toMatch(/aucune avant, 2 Go maintenant/);
    }
    expect(said('transcripts_allowed', 'yes', 'no')).toContain('les transcriptions ne peuvent plus être partagées');
    expect(said('project_creators', 'everyone', 'some_groups')).toMatch(/tout le monde avant, les administrateurs et certains groupes maintenant/);
    expect(said('project_creators', 'some_groups', 'some_groups')).toContain('la liste des groupes');
    expect(said('allowed_groups', 'everyone', 'some_groups')).toContain('qui peut se connecter');
    expect(said('allowed_groups', 'some_groups', 'some_groups')).toContain('la liste des groupes qui peuvent se connecter');
    expect(said('admin_group', 'one_group', 'one_group')).toContain('c’est désormais un autre');
    expect(said('admin_group', 'none', 'one_group')).toContain('a désigné un groupe');
    expect(said('admin_group', 'one_group', 'none')).toContain('a retiré le groupe');
    expect(said('team_settings', 'none', 'some')).toContain('a ajouté des réglages d’équipe');
    expect(said('team_settings', 'some', 'some')).toContain('a changé les réglages d’équipe');
    expect(said('team_settings', 'some', 'none')).toContain('a retiré les réglages d’équipe');
  });

  it('says oneself and another apart', () => {
    expect(sentence(event('role_removed', { person: bruno }))).toBe('Bruno Petit a quitté le projet.');
    expect(sentence(event('role_removed'))).toBe('Bruno Petit a retiré Emma Leroy du projet.');
    expect(sentence(event('person_looked_up'))).toContain('Emma Leroy');
  });
});

describe('days chosen in the browser’s time zone', () => {
  let zone: string | undefined;
  beforeAll(() => {
    zone = process.env.TZ;
    process.env.TZ = 'Europe/Paris';
  });
  afterAll(() => {
    process.env.TZ = zone;
  });
  const hours = (date: string) => {
    const { from, until } = dayBounds(date, date);
    return (Number(until) - Number(from)) / 3_600_000;
  };

  it('are whole days, the days the clock changes included', () => {
    expect(dayBounds('2027-03-28', '2027-03-28')).toEqual({ from: String(Date.parse('2027-03-27T23:00:00Z')), until: String(Date.parse('2027-03-28T22:00:00Z')) });
    expect(hours('2027-03-28')).toBe(23);
    expect(hours('2027-10-31')).toBe(25);
    expect(hours('2027-06-15')).toBe(24);
  });

  it('may be left open at either end', () => {
    expect(dayBounds('', '')).toEqual({});
    expect(Object.keys(dayBounds('2027-01-01', ''))).toEqual(['from']);
    expect(Object.keys(dayBounds('', '2027-01-01'))).toEqual(['until']);
    // Before 1970 there is nothing, and the server takes no sign.
    expect(dayBounds('1900-01-01', '').from).toBe('0');
  });
});
