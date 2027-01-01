// What each screen reads, as TanStack Query options (cached, shared, refreshed live).

import { infiniteQueryOptions, queryOptions } from "@tanstack/react-query";
import { api, unwrap, type Schemas } from "./client";

/** Health words change with time even when no count does ("silent for 47 min"). */
const HEALTH_REFRESH_MS = 15_000;

/** The cursor for a list's next page: absent on the last. */
const nextPage = (page: { next_before?: string | null }) => page.next_before ?? null;

/** Every loaded page's items in order (for lists whose order can't move between pages). */
export function loaded<P, T>(data: { pages: P[] } | undefined, items: (page: P) => T[]): T[] {
  return (data?.pages ?? []).flatMap(items);
}

export const session = queryOptions({
  queryKey: ["session"],
  queryFn: async () => unwrap(await api.GET("/session")),
  staleTime: 60_000,
  retry: false,
});

export const engine = queryOptions({
  queryKey: ["engine"],
  queryFn: async () => unwrap(await api.GET("/engine")),
  refetchInterval: HEALTH_REFRESH_MS,
});

/**
 * The license: this build's edition, what its installed file grants, and a banner's sentence when
 * someone should act (it's ending or has ended). Read rarely: it changes when a file is installed.
 */
export const license = queryOptions({
  queryKey: ["license"],
  queryFn: async () => unwrap(await api.GET("/license")),
  staleTime: 10 * 60_000,
  refetchInterval: 60 * 60_000,
});

/** Which interfaces a list shows: searched and filtered by the engine (`GET /interfaces`). */
export interface InterfaceFilter {
  q?: string;
  mine?: boolean;
  attention?: boolean;
  quarantined?: boolean;
  field?: string;
  value?: string;
  sort?: "worst" | "name";
}

/** Interfaces, worst first (or by name), a page at a time, with counts over all of them. */
export const interfaces = (filter: InterfaceFilter = {}, limit = PAGE) =>
  infiniteQueryOptions({
    queryKey: ["interfaces", "list", filter, limit],
    queryFn: async ({ pageParam }) =>
      unwrap(
        await api.GET("/interfaces", {
          params: { query: { ...filter, q: filter.q || undefined, before: pageParam ?? undefined, limit } },
        }),
      ),
    initialPageParam: null as string | null,
    getNextPageParam: (page) => page.next_before ?? null,
    refetchInterval: HEALTH_REFRESH_MS,
  });

/**
 * The interfaces loaded so far, each once: worst first, one whose health changed between two
 * pages can come in both: it stays where it came first.
 */
export function loadedInterfaces(data: { pages: { interfaces: Schemas["InterfaceStatus"][] }[] } | undefined) {
  const seen = new Map<string, Schemas["InterfaceStatus"]>();
  for (const i of (data?.pages ?? []).flatMap((p) => p.interfaces)) if (!seen.has(i.name)) seen.set(i.name, i);
  return [...seen.values()];
}

/** Only the counts over every interface (the navigation's and the overview's), no page. */
export const interfaceTotals = queryOptions({
  queryKey: ["interfaces", "totals"],
  queryFn: async () => unwrap(await api.GET("/interfaces", { params: { query: { limit: 0 } } })).totals,
  refetchInterval: HEALTH_REFRESH_MS,
});

export const iface = (name: string) =>
  queryOptions({
    queryKey: ["interfaces", name],
    queryFn: async () => unwrap(await api.GET("/interfaces/{name}", { params: { path: { name } } })),
    refetchInterval: HEALTH_REFRESH_MS,
  });

/**
 * A destination's paused keys and how many messages each holds (which key, and why, only for callers
 * with `payloads`). Under `interfaces`, so an action's refresh fetches it again.
 */
export const keyPauses = (name: string, destination: string) =>
  queryOptions({
    queryKey: ["interfaces", name, "keys", destination],
    queryFn: async () =>
      unwrap(
        await api.GET("/interfaces/{name}/destinations/{destination}/keys", {
          params: { path: { name, destination } },
        }),
      ),
    refetchInterval: HEALTH_REFRESH_MS,
  });

/** Which part of an interface a history shows: all of it, its source, or one destination. */
export type HistoryPart = { kind: "whole" } | { kind: "source" } | { kind: "destination"; name: string };

/**
 * An interface's timeline (commits, deployments, the audit log, documentation), newest first, a page at a time;
 * narrowed to one part when asked.
 */
export const history = (name: string, all: boolean, part: HistoryPart = { kind: "whole" }) =>
  infiniteQueryOptions({
    queryKey: ["history", name, all, part],
    queryFn: async ({ pageParam }) =>
      unwrap(
        await api.GET("/interfaces/{name}/history", {
          params: {
            path: { name },
            query: {
              before: pageParam ?? undefined,
              limit: 50,
              all,
              source: part.kind === "source" ? true : undefined,
              destination: part.kind === "destination" ? part.name : undefined,
            },
          },
        }),
      ),
    initialPageParam: null as string | null,
    getNextPageParam: (page) => page.next_before ?? null,
  });

export const STATUSES = ["pending", "sent", "filtered", "quarantined", "duplicate"] as const;
export type MessageStatus = (typeof STATUSES)[number];

export const PAGE = 100;

/** An interface's messages, newest first, a page at a time (older pages as you scroll). */
export const messages = (name: string, status?: MessageStatus) =>
  infiniteQueryOptions({
    queryKey: ["messages", name, status ?? "all"],
    queryFn: async ({ pageParam }) =>
      unwrap(
        await api.GET("/interfaces/{name}/messages", {
          params: { path: { name }, query: { status, before: pageParam ?? undefined, limit: PAGE } },
        }),
      ),
    initialPageParam: null as number | null,
    getNextPageParam: (page) => page.next_before ?? null,
  });

/** Quarantined deliveries across interfaces (or one interface or destination), newest first. */
export const quarantine = (filter: { interface?: string; destination?: string }) =>
  infiniteQueryOptions({
    queryKey: ["quarantine", filter.interface ?? "", filter.destination ?? ""],
    queryFn: async ({ pageParam }) =>
      unwrap(
        await api.GET("/quarantine", {
          params: { query: { ...filter, before: pageParam ?? undefined, limit: PAGE } },
        }),
      ),
    initialPageParam: null as string | null,
    getNextPageParam: (page) => page.next_before ?? null,
  });

export const message = (id: number) =>
  queryOptions({
    queryKey: ["message", id],
    queryFn: async () => unwrap(await api.GET("/messages/{id}", { params: { path: { id } } })),
  });

/** Where each backlog sits, most waiting first, a page at a time (each destination listed reads its lanes). */
export const hotspots = (name?: string, lanes = 20, q = "") =>
  infiniteQueryOptions({
    queryKey: ["hotspots", name ?? "", lanes, q],
    queryFn: async ({ pageParam }) =>
      unwrap(
        await api.GET("/hotspots", {
          params: { query: { interface: name, lanes, q: q || undefined, before: pageParam ?? undefined, limit: 20 } },
        }),
      ),
    initialPageParam: null as string | null,
    getNextPageParam: nextPage,
    refetchInterval: HEALTH_REFRESH_MS,
  });

/** Where an interface's latest messages went: by lane, worker, key and cluster member (read when asked). */
export const traffic = (name: string, last = 1000) =>
  queryOptions({
    queryKey: ["traffic", name, last],
    queryFn: async () =>
      unwrap(await api.GET("/interfaces/{name}/traffic", { params: { path: { name }, query: { last } } })),
    refetchInterval: HEALTH_REFRESH_MS,
  });

export type MessageSearch = {
  key?: string;
  control_id?: string;
  text?: string;
  type?: string;
  interface?: string;
  status?: string;
  from?: string;
  to?: string;
};

/** Something to search by: a search with none isn't run (each one is audited). */
export const searchAsked = (s: MessageSearch) => Object.values(s).some((v) => typeof v === "string" && v !== "");

/**
 * Messages, hot and archived, newest first (1.3.4): by key or control id an index lookup; otherwise
 * a scan of at most 31 days, a second's work a page (a page can be short or empty, with `next`).
 * Audited, so only when asked.
 */
export const messageSearch = (search: MessageSearch) =>
  infiniteQueryOptions({
    queryKey: ["search", search],
    queryFn: async ({ pageParam }) =>
      unwrap(
        await api.GET("/search", {
          params: { query: { ...search, page: pageParam ?? undefined, limit: PAGE } },
        }),
      ),
    initialPageParam: null as string | null,
    getNextPageParam: (page: Schemas["SearchResults"]) => page.next ?? null,
    enabled: searchAsked(search),
    staleTime: Infinity,
  });

/** An archived message's payload (1.3.4): a payload read, audited. */
export const archivedMessage = (name: string, id: number, receivedAt: string) =>
  queryOptions({
    queryKey: ["archived", name, id, receivedAt],
    queryFn: async () =>
      unwrap(
        await api.GET("/archive/{interface}/{id}", {
          params: { path: { interface: name, id }, query: { received_at: receivedAt } },
        }),
      ),
    staleTime: Infinity,
  });

export type ImpactSearch = { vendor?: string; application?: string; host?: string; resolve?: boolean };

/** Which interfaces a vendor, application or host touches (exactly one of the three), a page of hits at a time. */
export const impact = (search: ImpactSearch) =>
  infiniteQueryOptions({
    queryKey: ["impact", search],
    queryFn: async ({ pageParam }) =>
      unwrap(
        await api.GET("/impact", { params: { query: { ...search, before: pageParam ?? undefined, limit: PAGE } } }),
      ),
    initialPageParam: null as string | null,
    getNextPageParam: nextPage,
    enabled: Boolean(search.vendor || search.application || search.host),
    staleTime: 60_000,
  });

/** What Find groups its answers by, as the engine names them, in its order. */
export const FIND_GROUPS = {
  interface: "Interfaces",
  destination: "Destinations",
  asset: "Assets",
  owner: "Owners",
  application: "Applications",
  vendor: "Vendors",
  variable: "Variables",
  secret: "Secrets",
  setting: "Settings",
  code: "Code",
};
export type FindGroup = keyof typeof FIND_GROUPS;
export type FindSearch = { q?: string; group?: FindGroup };

/** Everything but messages with these words in it: the first few of each group, or one group a page at a time. */
export const find = ({ q, group }: FindSearch) =>
  infiniteQueryOptions({
    queryKey: ["find", group, q],
    queryFn: async ({ pageParam }) =>
      unwrap(
        await api.GET("/find", {
          params: { query: { q, group, before: pageParam ?? undefined, limit: group ? PAGE : undefined } },
        }),
      ),
    initialPageParam: null as string | null,
    getNextPageParam: nextPage,
    enabled: Boolean(q),
    // While the words change, the last answer stays; another group's never stands in for this one's.
    placeholderData: (previous, last) => (last?.queryKey[1] === group ? previous : undefined),
  });

/** The Assets page: the list's filters, or one asset by its kind and name. */
export type AssetSearch = { kind?: string; name?: string; unused?: boolean };

/** What interfaces share, by kind and name, a page at a time, searched by the engine. */
export const assets = (filter: { kind?: string; unused?: boolean; q?: string }) =>
  infiniteQueryOptions({
    queryKey: ["assets", "list", filter],
    queryFn: async ({ pageParam }) =>
      unwrap(
        await api.GET("/assets", {
          params: { query: { ...filter, q: filter.q || undefined, before: pageParam ?? undefined, limit: PAGE } },
        }),
      ),
    initialPageParam: null as string | null,
    getNextPageParam: nextPage,
    placeholderData: (previous) => previous,
  });

/** One shared thing, with the interfaces it touches a page at a time. */
export const asset = (kind: string, name: string, q: string) =>
  infiniteQueryOptions({
    queryKey: ["assets", "one", kind, name, q],
    queryFn: async ({ pageParam }) =>
      unwrap(
        await api.GET("/assets/detail", {
          params: { query: { kind, name, q: q || undefined, before: pageParam ?? undefined, limit: PAGE } },
        }),
      ),
    initialPageParam: null as string | null,
    getNextPageParam: nextPage,
    // Only while its search changes: another asset's page never shows this one's.
    placeholderData: (previous, last) =>
      last?.queryKey[2] === kind && last.queryKey[3] === name ? previous : undefined,
  });

/** Owners, by name, a page at a time, searched by the engine. */
export const owners = (filter: { q?: string; unreachable?: boolean } = {}) =>
  infiniteQueryOptions({
    queryKey: ["owners", "list", filter],
    queryFn: async ({ pageParam }) =>
      unwrap(
        await api.GET("/owners", {
          params: { query: { ...filter, q: filter.q || undefined, before: pageParam ?? undefined, limit: PAGE } },
        }),
      ),
    initialPageParam: null as string | null,
    getNextPageParam: nextPage,
  });

/** Who owns an interface and its destinations (a group each). */
export const ownersOf = (name: string) =>
  queryOptions({
    queryKey: ["owners", "of", name],
    queryFn: async () => unwrap(await api.GET("/owners", { params: { query: { interface: name, limit: 1000 } } })),
  });

/** The first few owners whose names (or what they own) have `q`: a picker's choices. */
export const ownersLike = (q: string) =>
  queryOptions({
    queryKey: ["owners", "like", q],
    queryFn: async () => unwrap(await api.GET("/owners", { params: { query: { q: q || undefined, limit: PICKER } } })),
    placeholderData: (previous) => previous,
  });

/** One owner's group, written exactly so (ignoring case): what a move starts from. */
export const ownerNamed = (owner: string) =>
  queryOptions({
    queryKey: ["owners", "named", owner],
    queryFn: async () => unwrap(await api.GET("/owners", { params: { query: { owner, limit: 1 } } })).groups[0] ?? null,
    enabled: owner !== "",
  });

/** How many people a picker offers at once: type to find the rest. */
export const PICKER = 20;

/** The accounts that can own things whose name, username or email has `q`, for choosing a new owner. */
export const ownerPeople = (q = "") =>
  queryOptions({
    queryKey: ["owners", "people", q],
    queryFn: async () =>
      unwrap(await api.GET("/owners/people", { params: { query: { q: q || undefined, limit: PICKER } } })),
    staleTime: 60_000,
    placeholderData: (previous) => previous,
  });

/** Each interface's retention, by name, a page at a time, with the partitions kept and the held area. */
export const retention = (filter: { q?: string; busy?: boolean } = {}) =>
  infiniteQueryOptions({
    queryKey: ["retention", filter],
    queryFn: async ({ pageParam }) =>
      unwrap(
        await api.GET("/retention", {
          params: { query: { ...filter, q: filter.q || undefined, before: pageParam ?? undefined, limit: PAGE } },
        }),
      ),
    initialPageParam: null as string | null,
    getNextPageParam: nextPage,
    // A change in progress counts down its rows.
    refetchInterval: HEALTH_REFRESH_MS,
  });

/**
 * What drops and is purged in the next days (1.3.5): read from the catalog and the engine's
 * counts, so cheap, but it changes only hourly (the drop) and daily (the counts' days).
 */
export const upcoming = queryOptions({
  queryKey: ["retention", "upcoming"],
  queryFn: async () => unwrap(await api.GET("/retention/upcoming", { params: { query: { days: 7 } } })),
  staleTime: 5 * 60_000,
});

/** What each interface stores and where the stores are heading (1.3.5); changes slowly. */
export const storage = queryOptions({
  queryKey: ["storage"],
  queryFn: async () => unwrap(await api.GET("/storage")),
  staleTime: 5 * 60_000,
});

/** Draining is followed closely: it's what someone waits on during an upgrade. */
export const drain = queryOptions({
  queryKey: ["drain"],
  queryFn: async () => unwrap(await api.GET("/drain")),
  refetchInterval: (query) => (query.state.data?.state === "draining" ? 2_000 : HEALTH_REFRESH_MS),
});

/** Everyone's tokens, by name, a page at a time, searched by the engine. */
export const tokens = (q = "") =>
  infiniteQueryOptions({
    queryKey: ["tokens", q],
    queryFn: async ({ pageParam }) =>
      unwrap(
        await api.GET("/tokens", {
          params: { query: { q: q || undefined, before: pageParam ?? undefined, limit: PAGE } },
        }),
      ),
    initialPageParam: null as string | null,
    getNextPageParam: nextPage,
  });

/** The accounts, by username, a page at a time, searched by the engine. */
export const users = (q = "") =>
  infiniteQueryOptions({
    queryKey: ["users", q],
    queryFn: async ({ pageParam }) =>
      unwrap(
        await api.GET("/users", {
          params: { query: { q: q || undefined, before: pageParam ?? undefined, limit: PAGE } },
        }),
      ),
    initialPageParam: null as string | null,
    getNextPageParam: nextPage,
  });

/** The signed-in person's own account (people only: a token has none). */
export const account = queryOptions({
  queryKey: ["me", "account"],
  queryFn: async () => unwrap(await api.GET("/me")),
});

/** Your second factor: whether you have one, recovery codes left, whether one is required. */
export const mySecondFactor = queryOptions({
  queryKey: ["me", "second-factor"],
  queryFn: async () => unwrap(await api.GET("/me/second-factor")),
});

/** Your sessions, this one first, then the newest. */
export const mySessions = infiniteQueryOptions({
  queryKey: ["me", "sessions"],
  queryFn: async ({ pageParam }) =>
    unwrap(await api.GET("/me/sessions", { params: { query: { before: pageParam ?? undefined, limit: PAGE } } })),
  initialPageParam: null as string | null,
  getNextPageParam: nextPage,
});

/** Your own tokens, by name. */
export const myTokens = infiniteQueryOptions({
  queryKey: ["me", "tokens"],
  queryFn: async ({ pageParam }) =>
    unwrap(await api.GET("/me/tokens", { params: { query: { before: pageParam ?? undefined, limit: PAGE } } })),
  initialPageParam: null as string | null,
  getNextPageParam: nextPage,
});

/** `from` and `to` are times (ISO 8601): the page turns the days typed in the filter into them. */
export interface AuditSearch {
  actor?: string;
  action?: string;
  interface?: string;
  message?: number;
  since?: string;
  until?: string;
}

/** The audit log, newest first, a page at a time (needs the `audit` permission). */
export const audit = (filter: AuditSearch) =>
  infiniteQueryOptions({
    queryKey: ["audit", filter],
    queryFn: async ({ pageParam }) =>
      unwrap(
        await api.GET("/audit", { params: { query: { ...filter, before: pageParam ?? undefined, limit: PAGE } } }),
      ),
    initialPageParam: null as number | null,
    getNextPageParam: (page) => page.next_before ?? null,
  });

/** Who looked at a message's payload (for those who may read the audit log). */
export const messageReaders = (id: number) =>
  queryOptions({
    queryKey: ["audit", "readers", id],
    queryFn: async () =>
      unwrap(
        await api.GET("/audit", { params: { query: { message: id, action: "message.payload.read", limit: 50 } } }),
      ),
  });

/** What the signed-in person did themselves. */
export const myActivity = queryOptions({
  queryKey: ["me", "activity"],
  queryFn: async () => unwrap(await api.GET("/me/activity", { params: { query: { limit: 25 } } })),
});

export interface DocsFilter {
  level?: "interface" | "destination" | "resource";
  q?: string;
  field?: string;
  value?: string;
}

/** The company-defined documentation fields and entries' values, a page at a time (the project's files, so rarely changing). */
export const docs = (filter: DocsFilter = {}) =>
  infiniteQueryOptions({
    queryKey: ["docs", "list", filter],
    queryFn: async ({ pageParam }) =>
      unwrap(
        await api.GET("/docs", {
          params: { query: { ...filter, q: filter.q || undefined, before: pageParam ?? undefined, limit: PAGE } },
        }),
      ),
    initialPageParam: null as string | null,
    getNextPageParam: nextPage,
    staleTime: 60_000,
  });

/** Only the fields, with the values in use and what's missing over every entry (no entries). */
export const docsFields = queryOptions({
  queryKey: ["docs", "fields"],
  queryFn: async () => unwrap(await api.GET("/docs", { params: { query: { limit: 0 } } })),
  staleTime: 60_000,
});

/** An interface's own entry and its destinations'. */
export const docsOf = (name: string) =>
  queryOptions({
    queryKey: ["docs", "of", name],
    queryFn: async () => unwrap(await api.GET("/docs", { params: { query: { interface: name, limit: 1000 } } })),
    staleTime: 60_000,
  });

export interface AlertFilter {
  q?: string;
  interface?: string;
  open?: boolean;
  silenced?: boolean;
}

/** Alerts, open ones first, a page at a time, with counts over all of them and what happened lately. */
export const alerts = (filter: AlertFilter = {}) =>
  infiniteQueryOptions({
    queryKey: ["alerts", "list", filter],
    queryFn: async ({ pageParam }) =>
      unwrap(
        await api.GET("/alerts", {
          params: { query: { ...filter, q: filter.q || undefined, before: pageParam ?? undefined, limit: PAGE } },
        }),
      ),
    initialPageParam: null as string | null,
    getNextPageParam: nextPage,
    refetchInterval: HEALTH_REFRESH_MS,
  });

/** The open alerts' counts and the worst few (the header's and the overview's). */
export const openAlerts = queryOptions({
  queryKey: ["alerts", "open"],
  queryFn: async () => unwrap(await api.GET("/alerts", { params: { query: { open: true, limit: 5 } } })),
  refetchInterval: HEALTH_REFRESH_MS,
});

/** Where alerts go and how sending went lately (operators: it shows addresses). */
export const alertChannels = queryOptions({
  queryKey: ["alerts", "channels"],
  queryFn: async () => unwrap(await api.GET("/alerts/channels")),
  refetchInterval: HEALTH_REFRESH_MS,
});

/** Certificates the engine connects to (`remote`) or presents (`ours`), soonest expiry first, a page at a time, and its schedule. */
export const certificates = (side: "remote" | "ours") =>
  infiniteQueryOptions({
    queryKey: ["certificates", side],
    queryFn: async ({ pageParam }) =>
      unwrap(
        await api.GET("/certificates", { params: { query: { side, before: pageParam ?? undefined, limit: PAGE } } }),
      ),
    initialPageParam: null as string | null,
    getNextPageParam: nextPage,
    // Days left change at midnight UTC, not by the second.
    refetchInterval: 60_000,
  });

/** The certificates that need renewing, soonest first: the overview's few and the counts. */
export const certificatesToRenew = queryOptions({
  queryKey: ["certificates", "renew"],
  queryFn: async () => unwrap(await api.GET("/certificates", { params: { query: { renew: true, limit: 5 } } })),
  refetchInterval: 60_000,
});

/** What the engine listens on, by port, a page at a time (`ductus ports`). */
export const listening = (q = "") =>
  infiniteQueryOptions({
    queryKey: ["ports", "listening", q],
    queryFn: async ({ pageParam }) =>
      unwrap(
        await api.GET("/ports", {
          params: { query: { q: q || undefined, before: pageParam ?? undefined, limit: PAGE } },
        }),
      ),
    initialPageParam: null as string | null,
    getNextPageParam: nextPage,
    // The project doesn't change while the engine runs.
    staleTime: Infinity,
  });

/** What the engine connects to, its database first, a page at a time (`ductus ports`). */
export const outbound = (q = "") =>
  infiniteQueryOptions({
    queryKey: ["ports", "outbound", q],
    queryFn: async ({ pageParam }) =>
      unwrap(
        await api.GET("/ports/outbound", {
          params: { query: { q: q || undefined, before: pageParam ?? undefined, limit: PAGE } },
        }),
      ),
    initialPageParam: null as string | null,
    getNextPageParam: nextPage,
    staleTime: Infinity,
  });

/** The latest kept connection check and its report (operators). */
/** The database's health: the engine's last hourly look at its own tables (1.3.2). */
export const database = queryOptions({
  queryKey: ["database"],
  queryFn: async () => unwrap(await api.GET("/database")),
});

export const lastDoctorRun = queryOptions({
  queryKey: ["doctor", "last"],
  queryFn: async () => {
    const [last] = unwrap(await api.GET("/doctor/runs", { params: { query: { limit: 1 } } })).runs;
    if (!last) return null;
    const report = unwrap(await api.GET("/doctor/runs/{id}", { params: { path: { id: last.id } } }));
    return { run: last, report };
  },
});

/** The releases stored on this engine's database, newest first (the last 200). */
export const releases = queryOptions({
  queryKey: ["releases"],
  queryFn: async () => unwrap(await api.GET("/releases", { params: { query: { limit: 200 } } })),
});

/** One release: where it went, what it would change here, every check with its report. */
export const release = (id: string) =>
  queryOptions({
    queryKey: ["releases", id],
    queryFn: async () => unwrap(await api.GET("/releases/{id}", { params: { path: { id } } })),
  });

/** A release's manifest (every interface's version and files): only when someone opens it. */
export const releaseManifest = (id: string) =>
  queryOptions({
    queryKey: ["releases", id, "manifest"],
    queryFn: async () =>
      unwrap(await api.GET("/releases/{id}", { params: { path: { id }, query: { manifest: true } } })).manifest,
    staleTime: Infinity,
  });

/** One check of a release with its report (older checks come without: fetched when opened). */
export const releaseCheck = (id: string, check: number) =>
  queryOptions({
    queryKey: ["releases", id, "checks", check],
    queryFn: async () => unwrap(await api.GET("/releases/{id}/checks/{check}", { params: { path: { id, check } } })),
    staleTime: Infinity,
  });

/** What ran in this environment, newest first, one entry per run, a page at a time (release mode). */
export const runs = infiniteQueryOptions({
  queryKey: ["deployments"],
  queryFn: async ({ pageParam }) =>
    unwrap(await api.GET("/deployments", { params: { query: { before: pageParam ?? undefined, limit: PAGE } } })),
  initialPageParam: null as string | null,
  getNextPageParam: nextPage,
});

/** Deploys scheduled for a time here: those waiting, soonest first, then the last that ended (release mode). */
export const scheduled = queryOptions({
  queryKey: ["deployments", "scheduled"],
  queryFn: async () => unwrap(await api.GET("/deployments/scheduled")),
});

/** An interface's fixtures (the release's, in release mode), to try one. */
export const fixtures = (name: string) =>
  queryOptions({
    queryKey: ["interfaces", name, "fixtures"],
    queryFn: async () => unwrap(await api.GET("/interfaces/{name}/fixtures", { params: { path: { name } } })),
  });

/** An interface's tests as the gate last ran them for the release running here. */
export const interfaceTests = (name: string) =>
  queryOptions({
    queryKey: ["interfaces", name, "tests"],
    queryFn: async () => unwrap(await api.GET("/interfaces/{name}/tests", { params: { path: { name } } })),
  });

/** The engine this one pulls releases from, and its releases (only when one is set). */
export const upstream = queryOptions({
  queryKey: ["upstream"],
  queryFn: async () => unwrap(await api.GET("/upstream")),
  retry: false,
});
