// The pages, in the hash of the URL (`/#/trace/<id>`): the server serves only `/` and `/ui/*`, so every route of the
// page works offline and an unknown path stays the server's 404 (D-ui-3).
//   #/                    the trace list (search in the query: q, in, range, from, to, errors, model, user, ...)
//   #/trace/<id>          one trace (?span=<span id>&q=<the search>&in=<its side>)
//   #/why                 why the failed runs of a search failed (the search of the list; ?open=f0: a fact's example runs)
//   #/sessions            sessions (?user=..&range=..)
//   #/session/<id>        one session

import { createHashHistory, createRootRoute, createRoute, createRouter, lazyRouteComponent } from '@tanstack/react-router';
import { Layout } from './components/Layout';
import { FIELDS, questionOf, RANGE_LABELS, type ListSearch, type Range, type Side } from './lib/search';
import type { SessionsSearch } from './pages/SessionsPage';
import { TracesPage } from './pages/TracesPage';
import type { WhyPageSearch } from './pages/WhyPage';

// The trace list is in the first script; a trace and the sessions load their own script when first opened (F85).
const TracePage = lazyRouteComponent(() => import('./pages/TracePage'), 'TracePage');
const WhyPage = lazyRouteComponent(() => import('./pages/WhyPage'), 'WhyPage');
const SessionsPage = lazyRouteComponent(() => import('./pages/SessionsPage'), 'SessionsPage');
const SessionPage = lazyRouteComponent(() => import('./pages/SessionsPage'), 'SessionPage');

const str = (v: unknown): string | undefined => (typeof v === 'string' && v !== '' ? v : typeof v === 'number' ? String(v) : undefined);
const range = (v: unknown): Range | undefined => (typeof v === 'string' && v in RANGE_LABELS ? (v as Range) : undefined);
/** The side of a search; any other value is both sides, as a link with none. */
const side = (v: unknown): Side | undefined => (v === 'input' || v === 'output' ? v : undefined);

function listSearch(s: Record<string, unknown>): ListSearch {
  const out: ListSearch = { q: str(s.q), in: side(s.in), range: range(s.range), from: str(s.from), to: str(s.to), errors: s.errors === true || s.errors === 'true' || s.errors === 1 ? true : undefined };
  for (const f of FIELDS) out[f] = str(s[f]);
  return out;
}

const root = createRootRoute({ component: Layout });

const traces = createRoute({ getParentRoute: () => root, path: '/', validateSearch: listSearch, component: TracesPage });

const trace = createRoute({
  getParentRoute: () => root,
  path: '/trace/$traceId',
  validateSearch: (s: Record<string, unknown>): { span?: string; q?: string; in?: Side } => ({ span: str(s.span), q: str(s.q), in: side(s.in) }),
  component: TracePage,
});

const why = createRoute({
  getParentRoute: () => root,
  path: '/why',
  validateSearch: (s: Record<string, unknown>): WhyPageSearch => ({ ...questionOf(listSearch(s)), open: str(s.open) }),
  component: WhyPage,
});

const sessions = createRoute({
  getParentRoute: () => root,
  path: '/sessions',
  validateSearch: (s: Record<string, unknown>): SessionsSearch => ({ user: str(s.user), range: range(s.range), from: str(s.from), to: str(s.to) }),
  component: SessionsPage,
});

const session = createRoute({ getParentRoute: () => root, path: '/session/$sessionId', component: SessionPage });

export const routeTree = root.addChildren([traces, trace, why, sessions, session]);

export const router = createRouter({
  routeTree,
  history: createHashHistory(),
  defaultNotFoundComponent: NotFound,
  scrollRestoration: true,
});

export function NotFound() {
  return <main className="px-8 pt-11 text-[14px]">No such page.</main>;
}

declare module '@tanstack/react-router' {
  interface Register {
    router: typeof router;
  }
}
