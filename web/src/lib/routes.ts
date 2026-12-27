// The pages of the application, by their address.

export type Route =
  | { page: 'projects' }
  | { page: 'project'; id: string }
  | { page: 'account' }
  | { page: 'admin-people' }
  | { page: 'admin-projects' }
  | { page: 'admin-groups' }
  | { page: 'admin-rules' }
  | { page: 'admin-log' }
  | { page: 'not-found' };

export function routeOf(path: string): Route {
  if (path === '/') return { page: 'projects' };
  if (path === '/account') return { page: 'account' };
  if (path === '/admin' || path === '/admin/people') return { page: 'admin-people' };
  if (path === '/admin/projects') return { page: 'admin-projects' };
  if (path === '/admin/groups') return { page: 'admin-groups' };
  if (path === '/admin/rules') return { page: 'admin-rules' };
  if (path === '/admin/log') return { page: 'admin-log' };
  // An id goes into the addresses the API is asked at: nothing but an id is taken for one.
  const project = path.match(/^\/projects\/([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})$/);
  return project ? { page: 'project', id: project[1] } : { page: 'not-found' };
}

/** Where to sign in, to come back to `path`. */
export function signInAddress(path: string): string {
  const own = path.startsWith('/') && !path.startsWith('//') ? path : '/';
  return `/sign-in?to=${encodeURIComponent(own)}`;
}
