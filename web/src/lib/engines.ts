// What WebKit does not do as the two others do, put right once, before a button does its work.

export function engines(): void {
  document.addEventListener(
    'click',
    ({ target, detail }) => {
      const button = target instanceof Element ? target.closest('button') : null;
      if (!button) return;
      // A pointer's click leaves the focus on `<body>`, and a dialog would not know where to give it
      // back. `detail` is 0 for a key, which has the focus already, or submits from a field that
      // keeps it. The page does not move: a button half out of sight was clicked where it is.
      if (detail && document.activeElement !== button) button.focus({ preventScroll: true });
      // A date emptied by a script stays `:invalid`, and its form would not be sent.
      for (const input of button.form?.querySelectorAll<HTMLInputElement>('input[type=date]') ?? []) {
        if (input.validity.valid && input.matches(':invalid')) {
          input.type = 'text';
          input.type = 'date';
        }
      }
    },
    { capture: true },
  );
}
