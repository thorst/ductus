import { useMatchRoute, useNavigate, Link } from "@tanstack/react-router";
import { Search } from "lucide-react";
import { useEffect, useRef, useState, type FormEvent } from "react";
import { Input } from "@/components/ui/input";

/**
 * The header's box on every page: search everything but messages (`/find`). Ctrl+K (⌘K) goes to it
 * from anywhere; not a bare `/`, which a screen reader's or speech user's own keys would set off
 * (WCAG 2.1.4). The Find page has a box of its own, so the header's makes way for it there, and on a
 * narrow screen it's a link to that page.
 */
export function FindBox() {
  const onPage = Boolean(useMatchRoute()({ to: "/find" }));
  const navigate = useNavigate();
  const [text, setText] = useState("");
  const box = useRef<HTMLInputElement>(null);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key.toLowerCase() !== "k" || !(e.ctrlKey || e.metaKey) || e.altKey || e.shiftKey) return;
      // A dialog keeps the keyboard until it's closed.
      if (document.querySelector("[role=dialog]")) return;
      e.preventDefault();
      // Hidden by a narrow screen, or not there: the page has one that takes the keyboard.
      if (box.current?.offsetParent) box.current.select();
      else if (onPage) document.querySelector<HTMLInputElement>("#find")?.select();
      else void navigate({ to: "/find" });
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [navigate, onPage]);

  if (onPage) return null;
  const submit = (e: FormEvent) => {
    e.preventDefault();
    const q = text.trim();
    setText("");
    void navigate({ to: "/find", search: q ? { q } : {} });
  };
  return (
    <>
      <form onSubmit={submit} role="search" aria-label="The whole project" className="relative hidden w-64 md:block">
        <Search aria-hidden className="pointer-events-none absolute top-2 left-2.5 size-4 text-muted" />
        <Input
          ref={box}
          type="search"
          aria-label="Find anything"
          aria-keyshortcuts="Control+K Meta+K"
          title="Find anything but messages (Ctrl+K)"
          placeholder="Find anything…"
          className="h-8 pl-8 text-text"
          value={text}
          onChange={(e) => setText(e.target.value)}
        />
      </form>
      <Link to="/find" aria-label="Find anything" className="rounded-md p-1 text-header-fg md:hidden">
        <Search aria-hidden className="size-4" />
      </Link>
    </>
  );
}
