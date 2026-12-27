import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import { i18n } from '../from-app/i18n.svelte';
import { RULES, ruleSentence, type ServerRules } from './rules';

// The server's rules, read where they are written: one added there fails here until the page says it.
const server = readFileSync(new URL('../../../crates/khairan-server-store/src/policy.rs', import.meta.url), 'utf8');
const NAMED = [...new Set([...server.matchAll(/(?:plain|listed)\(\s*"([a-z_]+)"/g)].map((found) => found[1]))];

const usual: ServerRules = {
  transcripts_allowed: true,
  min_sync_interval_s: 1800,
  project_creators: 'everyone',
  allowed_groups: 'everyone',
  admin_group: 'none',
  sign_in_days: 7,
  audit_retention_days: 365,
  max_file_bytes: 33_554_432,
  max_project_bytes: null,
  max_person_bytes: null,
  max_server_bytes: null,
  old_after_days: null,
  team_settings: null,
};
const said = (name: string, more: Partial<ServerRules> = {}) => ruleSentence(name, { ...usual, ...more })?.replaceAll('\u00a0', ' ');

describe('the rules of the server, said', () => {
  it('has a sentence for every rule of the server, in French and in English', () => {
    expect(NAMED.length).toBeGreaterThan(8);
    try {
      for (const lang of ['fr', 'en'] as const) {
        i18n.lang = lang;
        for (const name of NAMED) expect(said(name), name).toMatch(/^[^{}_]{20,}$/);
      }
    } finally {
      i18n.lang = 'fr';
    }
    expect(said('not_a_rule')).toBeUndefined();
    // Every rule of the server is on the page, and the one that is not in the log.
    expect(RULES.map((rule) => rule.name).sort()).toEqual([...NAMED, 'old_after_days'].sort());
  });

  it('says each value apart', () => {
    for (const [name, values] of [
      ['transcripts_allowed', [true, false]],
      ['project_creators', ['everyone', 'administrators', 'some_groups']],
      ['allowed_groups', ['everyone', 'some_groups']],
      ['admin_group', ['none', 'one_group']],
      ['old_after_days', [null, 90]],
      ['max_project_bytes', [null, 33_554_432]],
      ['max_person_bytes', [null, 33_554_432]],
      ['max_server_bytes', [null, 33_554_432]],
      ['team_settings', [null, { text: '', left_out: [] }]],
    ] as const) {
      const sentences = values.map((value) => said(name, { [name]: value }));
      expect(new Set(sentences).size, name).toBe(values.length);
    }
  });

  it('writes a duration and a size in the largest unit that says them whole', () => {
    expect(said('min_sync_interval_s')).toContain('30 minutes');
    expect(said('min_sync_interval_s', { min_sync_interval_s: 3600 })).toContain('au moins 1 heure entre');
    expect(said('min_sync_interval_s', { min_sync_interval_s: 7200 })).toContain('2 heures');
    expect(said('min_sync_interval_s', { min_sync_interval_s: 1801 })).toContain('1801 secondes');
    expect(said('max_file_bytes')).toContain('32 Mo');
    expect(said('max_file_bytes', { max_file_bytes: 1000 })).toContain('1000 octets');
    expect(said('sign_in_days', { sign_in_days: 1 })).toContain('1 jour au plus');
    for (const name of ['max_project_bytes', 'max_person_bytes', 'max_server_bytes']) {
      expect(said(name, { [name]: 2_147_483_648 }), name).toMatch(/2\sGo au plus/);
    }
  });
});
