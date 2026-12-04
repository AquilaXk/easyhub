export function cookieHost(domain: unknown): string {
  return typeof domain === 'string' ? domain.replace(/^\./, '').toLowerCase() : '';
}

export function validSignOutSite(site: string): boolean {
  return site.length <= 253 && /^[a-z0-9-]+(?:\.[a-z0-9-]+)*$/.test(site);
}

function parent(host: string): string {
  const dot = host.indexOf('.');
  return dot < 0 ? '' : host.slice(dot + 1);
}

/** Partition keys do not change the cookie's own host scope. A shared
 * domain cookie on a parent is included if it can sign in the selected site. */
export function signOutCookieMatcher(sites: readonly string[]) {
  const scopes = new Set(sites);
  const sharedParents = new Set<string>();
  for (const site of scopes) {
    for (let host = parent(site); host; host = parent(host)) sharedParents.add(host);
  }
  return (domain: unknown, hostOnly?: boolean): boolean => {
    if (typeof domain !== 'string') return false;
    const host = cookieHost(domain);
    if ((hostOnly === false || (hostOnly === undefined && domain.startsWith('.'))) && sharedParents.has(host)) {
      return true;
    }
    for (let scope = host; scope; scope = parent(scope)) if (scopes.has(scope)) return true;
    return false;
  };
}
