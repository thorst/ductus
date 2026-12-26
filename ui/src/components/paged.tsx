// The pieces every paged list shares: its search box, and "Load more" with how many are listed.

import { Search } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { count } from "@/lib/format";

/** The engine searches (a long list paged without search wouldn't help anyone): debounce `value`. */
export function ListSearch({
  label,
  placeholder,
  value,
  onChange,
}: {
  label: string;
  placeholder: string;
  value: string;
  onChange: (value: string) => void;
}) {
  return (
    <div className="relative w-full max-w-sm">
      <Search aria-hidden className="pointer-events-none absolute top-2.5 left-3 size-4 text-muted" />
      <Input
        type="search"
        aria-label={label}
        placeholder={placeholder}
        className="pl-9"
        value={value}
        onChange={(e) => onChange(e.target.value)}
      />
    </div>
  );
}

/** "Load more" while the engine has more, and how many of how many are listed. */
export function LoadMore({
  query,
  shown,
  of,
  label = "Load more",
}: {
  query: { hasNextPage: boolean; isFetchingNextPage: boolean; fetchNextPage: () => unknown };
  shown: number;
  of?: number;
  /** The button's words ("Keep searching" for a search that reads as it goes). */
  label?: string;
}) {
  if (!query.hasNextPage) return null;
  return (
    <div className="mt-3 flex items-center gap-3">
      <Button
        variant="outline"
        size="sm"
        disabled={query.isFetchingNextPage}
        onClick={() => void query.fetchNextPage()}
      >
        {query.isFetchingNextPage ? "Loading…" : label}
      </Button>
      {of !== undefined && (
        <span className="text-sm text-muted">
          {count(shown)} of {count(of)} listed
        </span>
      )}
    </div>
  );
}
