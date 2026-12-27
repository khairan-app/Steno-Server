// What was just done, said once: shown, and read out by a screen reader.

export const notice = $state({ text: '' });
let timer: ReturnType<typeof setTimeout>;

export function announce(text: string): void {
  clearTimeout(timer);
  notice.text = text;
  timer = setTimeout(() => (notice.text = ''), 6000);
}
