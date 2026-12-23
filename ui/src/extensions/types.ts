import type { LucideIcon } from "lucide-react";
import type { ReactNode } from "react";

/**
 * A console page a build adds to the core's (the official build's paid pages): a route and a link
 * in the navigation. Which pages a UI has is chosen when it's built: `DUCTUS_UI_EXTENSIONS` names
 * a module exporting `pages` (vite.config.ts), else `none.ts`'s (none). The engine embeds the UI it
 * was built with, so the official build builds its own (the Dockerfile's `ui` stage).
 *
 * A page calls its build's API operations with `request` (`@/api/client`): the core's generated
 * types don't know them. They're checked on the engine's side (`extensions::Api`, with who may
 * call each).
 */
export interface ExtensionPage {
  /** Its path in the console, `/license/usage`; not one of the core's. */
  path: string;
  /** The link's text in the navigation. */
  label: string;
  icon: LucideIcon;
  /** The navigation section it's listed in: `Reports` or `Engine`; none: the first (day to day). */
  heading?: string;
  /** Only admins see the link (the operations it calls say who may call them, whatever the link). */
  admin?: boolean;
  /** The page itself: a function component (the router takes no class components). */
  component: () => ReactNode;
}

/** A navigation section, as the layout lists them. */
export interface NavSection<L> {
  heading?: string;
  links: L[];
}

/**
 * The navigation with `pages` added: each at the end of its section (`heading`), a section the
 * core has no heading for added after the others. The core's sections are left as they were.
 */
export function withPages<L>(nav: NavSection<L>[], pages: ExtensionPage[], link: (p: ExtensionPage) => L) {
  const sections = nav.map((s) => ({ ...s, links: [...s.links] }));
  for (const page of pages) {
    let section = sections.find((s) => s.heading === page.heading);
    if (!section) sections.push((section = { heading: page.heading, links: [] }));
    section.links.push(link(page));
  }
  return sections;
}
