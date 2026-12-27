# Taken from the Khairan application

The files of this folder are a copy of parts of the Khairan application,
[`khairan-app/khairan`](https://github.com/khairan-app/khairan), at commit
`19716478c8c68ff9493e855e57e79ffe7f7a6b1b`. They are under the **MIT licence** of that repository
([`LICENSE`](LICENSE)), not under the server's licence.

It is a copy: nothing makes the two follow each other. A later change of the application's style is
brought here by hand, when it is worth it. Only what the pages use is copied.

| File | From (`app/ui/src/`) | What was changed |
|---|---|---|
| `tokens.css` | `app.css` | Only the tokens the pages use, each written once with `light-dark()`, so that a chosen theme is one `color-scheme`. No colour theme but the default one. |
| `base.css` | `app.css` | The reset, headings, focus ring, `.btn`, `.sr-only`, `.input` for lists: only those used. The page scrolls, and no `data:` image. |
| `Logo.svelte` | `lib/Logo.svelte`, `lib/appIcons.ts` | The mark only, in the current colour, without a `style` attribute. |
| `icon.svg` | `lib/appIcons.ts` | The default (`classic`) tile, as a file. |
| `Icon.svelte` | `lib/components/Icon.svelte` | Only the icons in use. |
| `i18n.svelte.ts` | `lib/i18n.svelte.ts` | The translations come from this application; the choice has its own key and nothing is stored while it follows the browser; French is always shown with unbreakable spaces, and « de » before a value that starts with a vowel is written « d’ » (the application does not). `tn` and `locale` as in the application. |
| `unbreakable.ts` | `lib/unbreakable.ts` | As it is. |
| `unbreakable.test.ts` | `lib/__tests__/unbreakable.test.ts` | The cases about the function itself. |
| `contrast.ts` | `lib/__tests__/themeContrast.ts`, `themeTokens.ts` | The WCAG ratio, and a reader of this folder's `tokens.css`; the pairs checked are the server's (`contrast.test.ts`). |
