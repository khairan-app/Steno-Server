// The pages change without a load: links of this origin are followed here.

export const router = $state({
  path: location.pathname,
  /** The page shown belongs to the administration, whatever its address says. */
  administering: false,
});

/** A page change that the focus has not followed yet. */
let moved = false;

export function navigate(path: string): void {
  if (path !== location.pathname) history.pushState(null, '', path);
  show();
  window.scrollTo(0, 0);
}

function show(): void {
  moved = true;
  router.administering = false;
  router.path = location.pathname;
}

window.addEventListener('popstate', show);

/** Follows a plain click on a link to a page of the application. */
export function followLink(event: MouseEvent): void {
  if (event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
  const link = (event.target as Element).closest('a');
  if (!link || link.target || link.origin !== location.origin || link.dataset.load !== undefined) return;
  event.preventDefault();
  navigate(link.pathname);
}

/**
 * On a page's heading: after a page change it takes the focus, so that the keyboard starts from
 * the new page and a screen reader says where one is.
 */
export function arrival(heading: HTMLElement): void {
  if (!moved) return;
  moved = false;
  heading.focus();
}
