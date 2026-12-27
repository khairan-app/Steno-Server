import { describe, expect, it } from 'vitest';
import { unbreakable } from './unbreakable';

/** The thin space, and the whole one. */
const _ = '\u202f';
const W = '\u00a0';

describe('a text in French', () => {
  it('has no line that starts with a sign, or that parts a number from its unit', () => {
    expect(unbreakable('Où ? Ici : « Cygne » ; bien ! 45 %')).toBe(`Où${_}? Ici${W}: «${_}Cygne${_}»${_}; bien${_}! 45${W}%`);
    expect(unbreakable('De 14 h à 18 h, 30 min de pause, 488 Mo')).toBe(`De 14${W}h à 18${W}h, 30${W}min de pause, 488${W}Mo`);
    expect(unbreakable('Supprimer « {name} » ?')).toBe(`Supprimer «${_}{name}${_}»${_}?`);
  });

  it('is otherwise as it was written', () => {
    for (const s of ['', 'Rien à dire.', 'Le 3 mars, 4 heures', '9:30, « ', 'https://example.com/?a=1', 'Trois  espaces', '3 minutes', `Déjà${_}: fait`]) {
      expect(unbreakable(s)).toBe(s);
    }
  });
});
