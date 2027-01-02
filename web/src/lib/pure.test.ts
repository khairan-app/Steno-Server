import { i18n, t } from '../from-app/i18n.svelte';
import { sameName, sentence } from './projects';
import { dateValue, endOf, endOfDay, endsAsked, lastDay } from './ends';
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
    expect(routeOf('/admin/log')).toEqual({ page: 'admin-log' });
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

describe('a name typed to confirm', () => {
  it('is the name shown, however its spaces and accents were typed', () => {
    expect(sameName(' Comite\u0301  produit ', 'Comité produit')).toBe(true);
    expect(sameName('Comité produit', 'Comité  produit')).toBe(true);
  });
  it('is not another one, nor nothing', () => {
    for (const typed of ['comité produit', 'Comité', '', '   ']) expect(sameName(typed, 'Comité produit')).toBe(false);
    expect(sameName('', '   ')).toBe(false);
  });
});

describe('the history of a project', () => {
  it('names what happens to the project and its meetings', () => {
    const event = { at: '', by: { id: '1', name: 'Léa Martin' }, person: { id: '2', name: 'Bruno Petit' }, role: null, by_administrator: false, group: null, source: null, ends_at: null };
    const said = (action: string) => sentence({ ...event, action }).replaceAll('\u00a0', ' ');
    expect(said('project_archived')).toBe('Léa Martin a archivé le projet.');
    expect(said('project_reopened')).toBe('Léa Martin a rouvert le projet.');
    expect(said('template_taken')).toBe('Léa Martin a envoyé le modèle du projet, avec son contexte.');
    expect(said('meeting_removed')).toBe('Léa Martin a retiré une réunion partagée par Bruno Petit.');
  });
});

describe('a French « de » before a name', () => {
  const of = (name: string) => t('Rôle de {name}', { name });

  it('is « d’ » before a vowel, accents and capitals included', () => {
    for (const name of ['Emma Leroy', 'Émile Roux', 'inès', 'Ôdilon', 'Œdipe', 'Ursule']) {
      expect(of(name), name).toBe(`Rôle d’${name}`);
    }
  });

  it('stays before anything else', () => {
    for (const name of ['Bruno', 'Hugo', 'Yann', '', '« Atlas »', '3e étage', '@atelier']) {
      expect(of(name), name).toBe(`Rôle de ${name}`);
    }
  });

  it('is left alone in English', () => {
    i18n.lang = 'en';
    try {
      expect(of('Emma Leroy')).toBe('Role of Emma Leroy');
    } finally {
      i18n.lang = 'fr';
    }
  });
});

describe('the end of a role', () => {
  const end = (date: string) => new Date(endOfDay(date)).toISOString();

  it('is the instant the day chosen ends here, and reads back as that day', () => {
    for (const date of ['2027-01-31', '2027-03-28', '2027-12-31']) {
      expect(dateValue(lastDay(end(date))), date).toBe(date);
    }
  });

  it('keeps the instant of a day left as it was, chosen perhaps in another time zone', () => {
    const was = '2027-01-31T11:00:00Z';
    expect(endsAsked(endOf(was), 'reader')).toEqual({ ends_at: String(Date.parse(was)) });
    expect(endsAsked(endOf(was), 'owner')).toEqual({});
    expect(endsAsked(endOf(null), 'reader')).toEqual({});
    expect(endsAsked({ on: true, date: '2027-02-01', was }, 'reader')).toEqual({ ends_at: String(endOfDay('2027-02-01')) });
  });
});
