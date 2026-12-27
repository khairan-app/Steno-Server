// What was just done, said once: shown, and read out by a screen reader.

/** `times` counts what was said, so that what follows a change sees two of the same sentence. */
export const notice = $state({ text: '', times: 0 });
let timer: ReturnType<typeof setTimeout>;

export function announce(text: string): void {
  clearTimeout(timer);
  notice.text = text;
  notice.times += 1;
  timer = setTimeout(() => (notice.text = ''), 6000);
}
