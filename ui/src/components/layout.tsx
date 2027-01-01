import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Link, Outlet, useNavigate, type LinkProps } from "@tanstack/react-router";
import {
  Archive,
  Database,
  BadgeCheck,
  Bell,
  BookOpen,
  Boxes,
  Check,
  ChevronDown,
  CirclePause,
  Crosshair,
  FileText,
  Flame,
  HardDrive,
  KeyRound,
  LayoutDashboard,
  LogOut,
  Palette,
  Network,
  Package,
  UserRound,
  Radio,
  ScrollText,
  Search,
  ShieldAlert,
  Stethoscope,
  Users,
  type LucideIcon,
} from "lucide-react";
import { DropdownMenu } from "radix-ui";
import { useState } from "react";
import { useCanAudit, useIsAdmin } from "@/api/actions";
import { api } from "@/api/client";
import { useLiveUpdates, type LiveState } from "@/api/live";
import { forgetSync } from "@/api/appearance";
import { engine, interfaceTotals, license, session } from "@/api/queries";
import { useOpenAlerts } from "@/components/alerts";
import { FindBox } from "@/components/find-box";
import { Logo } from "@/components/logo";
import { count } from "@/lib/format";
import {
  forgetAppearanceHere,
  getSavedColors,
  getTheme,
  setTheme,
  THEME_LABELS,
  THEMES,
  type Theme,
} from "@/lib/theme";
import { cn } from "@/lib/utils";

import { withPages } from "@/extensions/types";
import { pages } from "@extensions";

type NavLink = {
  to: LinkProps["to"] & string;
  label: string;
  icon: LucideIcon;
  exact?: boolean;
  admin?: boolean;
  /** Only for those who may read the audit log. */
  audit?: boolean;
};

/** Day to day first; then reports; then running the engine itself. */
const CORE_NAV: { heading?: string; links: NavLink[] }[] = [
  {
    links: [
      { to: "/", label: "Overview", icon: LayoutDashboard, exact: true },
      { to: "/interfaces", label: "Interfaces", icon: Network },
      { to: "/quarantine", label: "Quarantine", icon: ShieldAlert },
      { to: "/alerts", label: "Alerts", icon: Bell },
      { to: "/hotspots", label: "Hotspots", icon: Flame },
      { to: "/search", label: "Search", icon: Search },
    ],
  },
  {
    heading: "Reports",
    links: [
      { to: "/impact", label: "Impact", icon: Crosshair },
      { to: "/assets", label: "Assets", icon: Boxes },
      { to: "/owners", label: "Owners", icon: Users },
      { to: "/documentation", label: "Documentation", icon: FileText },
      { to: "/storage", label: "Storage", icon: HardDrive },
    ],
  },
  {
    heading: "Engine",
    links: [
      { to: "/retention", label: "Retention", icon: Archive },
      { to: "/database", label: "Database", icon: Database },
      { to: "/drain", label: "Drain", icon: CirclePause },
      { to: "/connections", label: "Connections", icon: Stethoscope },
      { to: "/releases", label: "Releases", icon: Package },
      { to: "/users", label: "Users", icon: Users, admin: true },
      { to: "/tokens", label: "Tokens", icon: KeyRound, admin: true },
      { to: "/audit", label: "Audit", icon: ScrollText, audit: true },
      { to: "/license", label: "License", icon: BadgeCheck },
      { to: "/api-reference", label: "API reference", icon: BookOpen },
    ],
  },
];

/** With a build's own pages, each in its section (`src/extensions`). */
const NAV = withPages(CORE_NAV, pages, (p): NavLink => ({
  // Their paths aren't in the router's types (they're added when the UI is built).
  to: p.path as NavLink["to"],
  label: p.label,
  icon: p.icon,
  admin: p.admin,
}));

export function Layout() {
  const live = useLiveUpdates();
  const { data: info } = useQuery(engine);
  const draining = info && info.drain.state !== "accepting";
  return (
    <div className="flex min-h-screen flex-col">
      <a href="#main" className="sr-only focus:not-sr-only focus:absolute focus:z-50 focus:bg-panel focus:p-2">
        Skip to content
      </a>
      <header className="flex h-14 items-center gap-2 bg-header px-3 sm:gap-4 sm:px-4 text-header-fg">
        <Link to="/" className="flex items-center gap-2 font-semibold tracking-tight text-header-fg no-underline">
          <Logo className="size-7" />
          Ductus
        </Link>
        {info && (
          <span className="hidden text-sm opacity-80 sm:inline">
            {info.host} · {info.environment} · v{info.version}
          </span>
        )}
        <div className="ml-auto flex items-center gap-2 sm:gap-3">
          {draining && (
            <span className="rounded-full bg-warn px-2.5 py-0.5 text-xs font-semibold text-panel">
              {info.drain.state === "drained" ? "Drained" : "Draining"}
            </span>
          )}
          <FindBox />
          <AlertsBadge />
          <LiveDot state={live} />
          <UserMenu />
        </div>
      </header>
      {/* Narrow screens: the same links across the top (only one of the two navs is ever shown). */}
      <nav aria-label="Main" className="border-b bg-panel px-2 py-1 md:hidden">
        <NavLinks />
      </nav>
      <div className="flex flex-1">
        <nav aria-label="Main" className="hidden w-52 shrink-0 border-r bg-panel p-3 md:block">
          <NavLinks wide />
        </nav>
        <main id="main" className="min-w-0 flex-1 p-4 md:p-6">
          <LicenseBanner />
          <Outlet />
        </main>
      </div>
    </div>
  );
}

/**
 * While a license is ending or has ended (or the installed file isn't accepted): one sentence on
 * every page, with the way to the License page. Nothing stops messages; it says what gets locked.
 */
function LicenseBanner() {
  const { data } = useQuery(license);
  if (!data?.banner) return null;
  return (
    <div role="status" aria-label="License" className="mb-4 rounded-md border border-warn/50 bg-warn/10 p-3 text-sm">
      {data.banner}{" "}
      <Link to="/license" className="font-medium">
        License page
      </Link>
    </div>
  );
}

/** Narrow screens: one wrapping row of links. Wide: the sections with their headings. */
function NavLinks({ wide }: { wide?: boolean }) {
  const { data: totals } = useQuery(interfaceTotals);
  const isAdmin = useIsAdmin();
  const canAudit = useCanAudit();
  const quarantined = totals?.quarantined ?? 0;
  const { open } = useOpenAlerts();
  const item = ({ to, label, icon: Icon, exact }: NavLink) => (
    <li key={to}>
      <Link
        to={to}
        activeOptions={{ exact: exact ?? false }}
        className={cn(
          "flex items-center gap-2 rounded-md text-sm font-medium text-text no-underline hover:bg-hover hover:no-underline data-[status=active]:bg-accent-soft data-[status=active]:text-accent",
          wide ? "px-3 py-2" : "px-2 py-1.5",
        )}
      >
        <Icon aria-hidden className="size-4" />
        {label}
        {to === "/quarantine" && quarantined > 0 && (
          <span className="ml-auto rounded-full border border-bad/40 bg-bad/10 px-1.5 text-xs text-bad tabular-nums">
            {count(quarantined)}
          </span>
        )}
        {to === "/alerts" && open > 0 && (
          <span className="ml-auto rounded-full border border-bad/40 bg-bad/10 px-1.5 text-xs text-bad tabular-nums">
            {count(open)}
          </span>
        )}
      </Link>
    </li>
  );
  const sections = NAV.map((s) => ({
    ...s,
    links: s.links.filter((l) => (!l.admin || isAdmin) && (!l.audit || canAudit)),
  }));
  if (!wide) return <ul className="flex flex-wrap gap-1">{sections.flatMap((s) => s.links).map(item)}</ul>;
  return (
    <div className="space-y-4">
      {sections.map((s, n) => (
        <div key={n}>
          {s.heading && (
            <h2 className="mb-1 px-3 text-xs font-medium tracking-wide text-muted uppercase">{s.heading}</h2>
          )}
          <ul className="space-y-1">{s.links.map(item)}</ul>
        </div>
      ))}
    </div>
  );
}

/** Open alerts, in the header on every page: the count and how many are critical, as words. */
function AlertsBadge() {
  const { open, critical } = useOpenAlerts();
  if (open === 0) return null;
  const label = `${count(open)} open alert${open === 1 ? "" : "s"}`;
  return (
    <Link
      to="/alerts"
      className={cn(
        "flex items-center gap-1.5 rounded-full px-2.5 py-0.5 text-xs font-semibold text-panel no-underline hover:no-underline",
        critical > 0 ? "bg-bad" : "bg-warn",
      )}
    >
      <Bell aria-hidden className="size-3.5" />
      {label}
      {critical > 0 && <span className="hidden sm:inline">({count(critical)} critical)</span>}
    </Link>
  );
}

const LIVE: Record<LiveState, { label: string; className: string }> = {
  live: { label: "Live", className: "text-ok" },
  connecting: { label: "Connecting", className: "text-warn" },
  offline: { label: "Offline", className: "text-bad" },
};

function LiveDot({ state }: { state: LiveState }) {
  const { label, className } = LIVE[state];
  return (
    <span className="flex items-center gap-1.5 text-xs" title="Live updates from the engine">
      <Radio aria-hidden className={cn("size-4", className)} />
      <span className="opacity-90">{label}</span>
    </span>
  );
}

function UserMenu() {
  const { data: me } = useQuery(session);
  const [theme, setCurrent] = useState<Theme>(getTheme);
  const queryClient = useQueryClient();
  const navigate = useNavigate();
  const signOut = async () => {
    await api.DELETE("/session");
    // A person's choices are on the server: the next person here starts from the default.
    if (me?.kind === "user") forgetAppearanceHere();
    forgetSync();
    queryClient.clear();
    await navigate({ to: "/sign-in", search: {} });
  };
  return (
    // Colors may have been saved on the Appearance page since the menu was last open.
    <DropdownMenu.Root onOpenChange={(open) => open && setCurrent(getTheme())}>
      <DropdownMenu.Trigger className="flex items-center gap-1 rounded-md px-2 py-1 text-sm hover:bg-white/10">
        <span>{me?.name}</span>
        <span className="hidden opacity-70 sm:inline">({me?.role})</span>
        <ChevronDown aria-hidden className="size-4" />
      </DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content
          align="end"
          sideOffset={6}
          className="z-50 min-w-52 rounded-md border bg-panel p-1 text-sm text-text shadow-lg"
        >
          <DropdownMenu.Item
            onSelect={() => void navigate({ to: "/account" })}
            className="flex cursor-default items-center gap-2 rounded px-2 py-1.5 outline-none data-highlighted:bg-hover"
          >
            <UserRound aria-hidden className="size-4" />
            Account
          </DropdownMenu.Item>
          <DropdownMenu.Separator className="my-1 h-px bg-border" />
          <DropdownMenu.Label className="px-2 py-1.5 text-xs text-muted">Theme</DropdownMenu.Label>
          <DropdownMenu.RadioGroup
            value={theme}
            onValueChange={(value) => {
              // Custom with no colors chosen yet starts at choosing them.
              if (value === "custom" && !getSavedColors()) return void navigate({ to: "/appearance" });
              setTheme(value as Theme);
              setCurrent(value as Theme);
            }}
          >
            {THEMES.map((t) => (
              <DropdownMenu.RadioItem
                key={t}
                value={t}
                className="flex cursor-default items-center gap-2 rounded px-2 py-1.5 outline-none data-highlighted:bg-hover"
              >
                <span className="size-4">
                  <DropdownMenu.ItemIndicator>
                    <Check aria-hidden className="size-4" />
                  </DropdownMenu.ItemIndicator>
                </span>
                {THEME_LABELS[t]}
              </DropdownMenu.RadioItem>
            ))}
          </DropdownMenu.RadioGroup>
          <DropdownMenu.Item
            onSelect={() => void navigate({ to: "/appearance" })}
            className="flex cursor-default items-center gap-2 rounded px-2 py-1.5 outline-none data-highlighted:bg-hover"
          >
            <Palette aria-hidden className="size-4" />
            Customize colors…
          </DropdownMenu.Item>
          <DropdownMenu.Separator className="my-1 h-px bg-border" />
          <DropdownMenu.Item
            onSelect={signOut}
            className="flex cursor-default items-center gap-2 rounded px-2 py-1.5 outline-none data-highlighted:bg-hover"
          >
            <LogOut aria-hidden className="size-4" />
            Sign out
          </DropdownMenu.Item>
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu.Root>
  );
}
