import { Link } from "@tanstack/react-router";

/** A shared thing's name, linked to its Assets page: everything that uses it. */
export function AssetLink({ kind, name, className }: { kind: string; name: string; className?: string }) {
  return (
    <Link to="/assets" search={{ kind, name }} className={className}>
      {name}
    </Link>
  );
}
