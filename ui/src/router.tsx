import type { QueryClient } from "@tanstack/react-query";
import {
  createRootRouteWithContext,
  createRoute,
  createRouter,
  lazyRouteComponent,
  isRedirect,
  Outlet,
  redirect,
} from "@tanstack/react-router";
import { syncAppearance } from "@/api/appearance";
import { ApiError } from "@/api/client";
import {
  FIND_GROUPS,
  session,
  STATUSES,
  type AssetSearch,
  type FindGroup,
  type FindSearch,
  type ImpactSearch,
  type MessageSearch,
  type MessageStatus,
} from "@/api/queries";
import { Layout } from "@/components/layout";
import { DrainPage } from "@/pages/drain";
import { HotspotsPage } from "@/pages/hotspots";
import { SearchPage } from "@/pages/search";
import { ImpactPage } from "@/pages/impact";
import { InterfacePage } from "@/pages/interface";
import { InterfacesPage } from "@/pages/interfaces";
import { MessagePage } from "@/pages/message";
import { NotFound } from "@/pages/not-found";
import { OverviewPage } from "@/pages/overview";
import { OwnersPage } from "@/pages/owners";
import { QuarantinePage } from "@/pages/quarantine";
import { ReleasePage } from "@/pages/release";
import { ReleasesPage } from "@/pages/releases";
import { RetentionPage } from "@/pages/retention";
import { SignInPage } from "@/pages/sign-in";
import { TokensPage } from "@/pages/tokens";
import { UsersPage } from "@/pages/users";
import { pages } from "@extensions";

const root = createRootRouteWithContext<{ queryClient: QueryClient }>()({
  component: Outlet,
  notFoundComponent: NotFound,
});

const signIn = createRoute({
  getParentRoute: () => root,
  path: "/sign-in",
  validateSearch: (search: Record<string, unknown>): { redirect?: string } => ({
    redirect: typeof search.redirect === "string" && search.redirect.startsWith("/") ? search.redirect : undefined,
  }),
  component: SignInPage,
});

/** Every page but sign-in: needs a session (or goes to sign-in, and comes back after). */
const app = createRoute({
  getParentRoute: () => root,
  id: "app",
  beforeLoad: async ({ context, location }) => {
    try {
      const me = await context.queryClient.ensureQueryData(session);
      // A password an admin chose has to be changed, and a second factor set up where one is
      // required, before anything else works.
      const blocked = me.must_change_password || me.second_factor_required;
      if (blocked && location.pathname !== "/account") throw redirect({ to: "/account" });
      await syncAppearance(me);
    } catch (e) {
      if (isRedirect(e)) throw e;
      if (e instanceof ApiError && e.status === 401)
        throw redirect({ to: "/sign-in", search: { redirect: location.href } });
      throw e;
    }
  },
  component: Layout,
});

const overview = createRoute({ getParentRoute: () => app, path: "/", component: OverviewPage });

export interface DocsSearch {
  field?: string;
  value?: string;
}

const docsSearch = (search: Record<string, unknown>): DocsSearch => {
  const field = typeof search.field === "string" && search.field ? search.field : undefined;
  return { field, value: field && typeof search.value === "string" && search.value ? search.value : undefined };
};

export interface InterfacesSearch extends DocsSearch {
  /** Only the caller's own (`true`) or all (`false`); unset: the default for their role. */
  mine?: boolean;
}

const interfaces = createRoute({
  getParentRoute: () => app,
  path: "/interfaces",
  validateSearch: (search: Record<string, unknown>): InterfacesSearch => {
    const mine =
      search.mine === true || search.mine === "true"
        ? true
        : search.mine === false || search.mine === "false"
          ? false
          : undefined;
    return { ...docsSearch(search), mine };
  },
  component: InterfacesPage,
});

export interface InterfaceSearch {
  tab?: "flow" | "messages" | "history" | "try";
  status?: MessageStatus;
  /** The Try tab: a stored message to try (1.1.5, **Try with today's code**). */
  message?: number;
}

const iface = createRoute({
  getParentRoute: () => app,
  path: "/interfaces/$name",
  validateSearch: (search: Record<string, unknown>): InterfaceSearch => ({
    tab:
      search.tab === "flow" || search.tab === "messages" || search.tab === "history" || search.tab === "try"
        ? search.tab
        : undefined,
    status: STATUSES.find((s) => s === search.status),
    message: typeof search.message === "number" && Number.isInteger(search.message) ? search.message : undefined,
  }),
  component: InterfacePage,
});

export interface QuarantineSearch {
  interface?: string;
  destination?: string;
}

const quarantine = createRoute({
  getParentRoute: () => app,
  path: "/quarantine",
  validateSearch: (search: Record<string, unknown>): QuarantineSearch => ({
    interface: typeof search.interface === "string" && search.interface ? search.interface : undefined,
    destination: typeof search.destination === "string" && search.destination ? search.destination : undefined,
  }),
  component: QuarantinePage,
});

const str = (v: unknown) => (typeof v === "string" && v ? v : undefined);
const text = (v: unknown) => (typeof v === "number" && Number.isFinite(v) ? String(v) : str(v));

/** The audit log's filters; dates are days (`2026-10-13`) in the viewer's time zone. */
export interface AuditPageSearch {
  actor?: string;
  action?: string;
  interface?: string;
  message?: number;
  since?: string;
  until?: string;
}

export interface HotspotsSearch {
  interface?: string;
  destination?: string;
}

const hotspots = createRoute({
  getParentRoute: () => app,
  path: "/hotspots",
  validateSearch: (search: Record<string, unknown>): HotspotsSearch => ({
    interface: str(search.interface),
    destination: str(search.destination),
  }),
  component: HotspotsPage,
});

const search = createRoute({
  getParentRoute: () => app,
  path: "/search",
  validateSearch: (s: Record<string, unknown>): MessageSearch => ({
    // A key or control id is often all digits: typed into a link as `?key=100003` the router reads a
    // number, which is still the text searched for. Written by the form it's quoted in the URL, which
    // a hand-typed link of over 15 digits needs too (`?control_id="..."`): as a number it loses digits.
    key: text(s.key),
    control_id: text(s.control_id),
    text: text(s.text),
    type: str(s.type),
    interface: str(s.interface),
    status: str(s.status),
    from: str(s.from),
    to: str(s.to),
  }),
  component: SearchPage,
});

const impact = createRoute({
  getParentRoute: () => app,
  path: "/impact",
  validateSearch: (search: Record<string, unknown>): ImpactSearch => ({
    vendor: str(search.vendor),
    application: str(search.application),
    host: str(search.host),
    resolve: search.resolve === true || search.resolve === "true" ? true : undefined,
  }),
  component: ImpactPage,
});

/**
 * Its own chunk: opened before something shared is changed. With a kind and a name it shows that one
 * (not a path of its own: a shared file's name has slashes, and `/assets/…` is where the page's own
 * files are served).
 */
const assetsPage = createRoute({
  getParentRoute: () => app,
  path: "/assets",
  validateSearch: (search: Record<string, unknown>): AssetSearch => ({
    kind: str(search.kind),
    name: text(search.name),
    unused: search.unused === true || search.unused === "true" ? true : undefined,
  }),
  component: lazyRouteComponent(() => import("@/pages/assets"), "AssetsPage"),
});
/** Its own chunk: the header's box leads here. */
const findPage = createRoute({
  getParentRoute: () => app,
  path: "/find",
  validateSearch: (search: Record<string, unknown>): FindSearch => ({
    // A port or an id is a number in the URL (`?q=6661`), and still the text searched for.
    q: text(search.q),
    group: typeof search.group === "string" && search.group in FIND_GROUPS ? (search.group as FindGroup) : undefined,
  }),
  component: lazyRouteComponent(() => import("@/pages/find"), "FindPage"),
});
const owners = createRoute({
  getParentRoute: () => app,
  path: "/owners",
  validateSearch: (search: Record<string, unknown>): { q?: string } => ({ q: text(search.q) }),
  component: OwnersPage,
});
const retention = createRoute({ getParentRoute: () => app, path: "/retention", component: RetentionPage });
/** Its own chunk: opened when someone looks at the database's health. */
const databasePage = createRoute({
  getParentRoute: () => app,
  path: "/database",
  component: lazyRouteComponent(() => import("@/pages/database"), "DatabasePage"),
});
const drain = createRoute({ getParentRoute: () => app, path: "/drain", component: DrainPage });
/** Its own chunk: opened when a connection or a certificate needs a look. */
const doctor = createRoute({
  getParentRoute: () => app,
  path: "/connections",
  component: lazyRouteComponent(() => import("@/pages/doctor"), "DoctorPage"),
});
const tokens = createRoute({ getParentRoute: () => app, path: "/tokens", component: TokensPage });
/** Its own chunk: opened when someone plans disk. */
const storagePage = createRoute({
  getParentRoute: () => app,
  path: "/storage",
  component: lazyRouteComponent(() => import("@/pages/storage"), "StoragePage"),
});
/** Its own chunk: opened when someone installs or checks a license. */
const licensePage = createRoute({
  getParentRoute: () => app,
  path: "/license",
  component: lazyRouteComponent(() => import("@/pages/license"), "LicensePage"),
});
const users = createRoute({ getParentRoute: () => app, path: "/users", component: UsersPage });

/** Its own chunk: the audit log is read by a few people, now and then. */
const auditPage = createRoute({
  getParentRoute: () => app,
  path: "/audit",
  validateSearch: (search: Record<string, unknown>): AuditPageSearch => {
    const message = Number(search.message);
    const day = (v: unknown) => (typeof v === "string" && /^\d{4}-\d{2}-\d{2}$/.test(v) ? v : undefined);
    return {
      actor: str(search.actor),
      action: str(search.action),
      interface: str(search.interface),
      message: Number.isInteger(message) && message > 0 ? message : undefined,
      since: day(search.since),
      until: day(search.until),
    };
  },
  component: lazyRouteComponent(() => import("@/pages/audit"), "AuditPage"),
});

/** Its own chunk: opened when something is wrong (the header and the overview show what's open). */
const alertsPage = createRoute({
  getParentRoute: () => app,
  path: "/alerts",
  component: lazyRouteComponent(() => import("@/pages/alerts"), "AlertsPage"),
});

/** Its own chunk: opened from the user menu, rarely. */
const accountPage = createRoute({
  getParentRoute: () => app,
  path: "/account",
  component: lazyRouteComponent(() => import("@/pages/account"), "AccountPage"),
});

/** Its own chunk, fetched when opened: not part of a first visit's size (scripts/budget.mjs). */
const apiReference = createRoute({
  getParentRoute: () => app,
  path: "/api-reference",
  component: lazyRouteComponent(() => import("@/pages/api-reference"), "ApiReferencePage"),
});

/** Its own chunk too: the company's documentation fields, read when someone asks for them. */
const documentation = createRoute({
  getParentRoute: () => app,
  path: "/documentation",
  validateSearch: docsSearch,
  component: lazyRouteComponent(() => import("@/pages/documentation"), "DocumentationPage"),
});

/** Also on demand: it carries the color math (src/lib/colors.ts). */
const appearance = createRoute({
  getParentRoute: () => app,
  path: "/appearance",
  component: lazyRouteComponent(() => import("@/pages/appearance"), "AppearancePage"),
});

const releasesPage = createRoute({ getParentRoute: () => app, path: "/releases", component: ReleasesPage });
const releasePage = createRoute({ getParentRoute: () => app, path: "/releases/$id", component: ReleasePage });

const message = createRoute({
  getParentRoute: () => app,
  path: "/messages/$id",
  params: {
    parse: ({ id }) => ({ id: Number(id) }),
    stringify: ({ id }) => ({ id: String(id) }),
  },
  component: MessagePage,
});

/** A build's own pages (`src/extensions`); none in the community edition. */
const extensionPages = pages.map((p) =>
  createRoute({ getParentRoute: () => app, path: p.path, component: p.component }),
);

const tree = root.addChildren([
  signIn,
  app.addChildren([
    overview,
    interfaces,
    iface,
    quarantine,
    alertsPage,
    hotspots,
    search,
    impact,
    assetsPage,
    findPage,
    owners,
    documentation,
    retention,
    databasePage,
    storagePage,
    drain,
    doctor,
    releasesPage,
    releasePage,
    tokens,
    users,
    licensePage,
    auditPage,
    accountPage,
    apiReference,
    appearance,
    message,
    ...extensionPages,
  ]),
]);

export function makeRouter(queryClient: QueryClient) {
  return createRouter({ routeTree: tree, context: { queryClient }, defaultPreload: "intent", scrollRestoration: true });
}

declare module "@tanstack/react-router" {
  interface Register {
    router: ReturnType<typeof makeRouter>;
  }
}
