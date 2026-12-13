#!/usr/bin/env python3
"""What changed between two versions in what Ductus is built from, for the release notes, so a
change board can see a patch for what it is ("only rustls 0.23.45 -> 0.23.46 changed"):

    python3 scripts/dev/dependency-diff.py v1.0.0 v1.0.1    # two commits, tags or branches
    python3 scripts/dev/dependency-diff.py v1.0.0           # against this checkout's files

Prints Markdown: the Rust crates (Cargo.lock), the web UI's npm packages (ui/package-lock.json,
without the development ones), Rust itself, TypeScript's compiler and the images the Linux build
starts from. A crate that isn't on the libraries page (docs/reference/libraries.md lists every
crate in the binaries) is left out of the list and counted: tests use it, the program doesn't.
"""

import json
import re
import subprocess
import sys
import tomllib
from collections import defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent


def read(ref, path):
    """A file at a commit (None: in this checkout); empty when it isn't there."""
    if ref is None:
        file = ROOT / path
        return file.read_text(encoding="utf-8") if file.exists() else ""
    out = subprocess.run(["git", "-C", str(ROOT), "show", f"{ref}:{path}"], capture_output=True, encoding="utf-8")
    return out.stdout if out.returncode == 0 else ""


def crates(ref):
    """name -> its versions. Ours have Ductus's version and aren't dependencies; a crate from Git
    (our tiberius fork) is told apart by its commit."""
    found = defaultdict(set)
    for package in tomllib.loads(read(ref, "Cargo.lock")).get("package", []):
        source = package.get("source")
        if source is None:
            continue
        version = package["version"]
        if source.startswith("git+"):
            version += f" ({source.rsplit('#', 1)[-1][:7]})"
        found[package["name"]].add(version)
    return found


def npm(ref):
    found = defaultdict(set)
    for path, package in json.loads(read(ref, "ui/package-lock.json") or "{}").get("packages", {}).items():
        if path and not package.get("dev") and "version" in package:
            found[path.rsplit("node_modules/", 1)[-1]].add(package["version"])
    return found


def tools(ref):
    """The pinned things around the libraries, each with one version."""
    found = {}
    if match := re.search(r'^channel\s*=\s*"([^"]+)"', read(ref, "rust-toolchain.toml"), re.M):
        found["Rust"] = {match[1]}
    if match := re.search(r"^VERSION=(\S+)", read(ref, "scripts/dev/tsc.sh"), re.M):
        found["tsc"] = {match[1]}
    for image, digest in re.findall(r"^FROM (?:--platform=\S+ )?(\S+?)@sha256:([0-9a-f]+)", read(ref, "Dockerfile"), re.M):
        found[f"image {image.rsplit(':', 1)[0]}"] = {f"{image.rsplit(':', 1)[-1]} ({digest[:12]})"}
    return found


def changes(before, after):
    """(name, versions gone, versions new) for each name whose versions differ."""
    for name in sorted(before.keys() | after.keys()):
        gone, new = before.get(name, set()) - after.get(name, set()), after.get(name, set()) - before.get(name, set())
        if gone or new:
            yield name, ", ".join(sorted(gone)), ", ".join(sorted(new))


def line(name, gone, new):
    if gone and new:
        return f"`{name}` {gone} → {new}"
    return f"`{name}` {new} (added)" if new else f"`{name}` {gone} (removed)"


def main():
    if len(sys.argv) not in (2, 3):
        sys.exit(__doc__)
    old, new = sys.argv[1], sys.argv[2] if len(sys.argv) == 3 else None
    for ref in (old, new):
        if not read(ref, "Cargo.lock"):
            sys.exit(f"no Cargo.lock at {ref or 'this checkout'}: is the tag fetched (git fetch --tags)?")
    page = "docs/reference/libraries.md"
    shipped = set(re.findall(r"^\| `([^`]+)`", read(old, page) + read(new, page), re.M))
    rust = list(changes(crates(old), crates(new)))
    in_binary = [c for c in rust if c[0] in shipped]
    groups = [
        ("Rust crates in the program", in_binary),
        ("The web UI's packages", list(changes(npm(old), npm(new)))),
        ("Build tools and base images", [c for c in changes(tools(old), tools(new))]),
    ]
    lines = [line(*change).replace("`image ", "image `") for _, group in groups for change in group]
    print(f"## Libraries changed since {old.removeprefix('v')}\n")
    if not lines:
        print("None: the same libraries, compiler and base images.")
    elif len(lines) <= 3:
        print(f"Only {', '.join(lines)}.")
    else:
        # A minor's list can be hundreds long: folded, with its counts in sight.
        print("<details><summary>" + ", ".join(f"{title}: {len(group)}" for title, group in groups if group) + "</summary>\n")
        for title, group in groups:
            if group:
                print(f"**{title}**\n")
                for change in group:
                    print("- " + line(*change).replace("`image ", "image `"))
                print()
        print("</details>")
    if others := len(rust) - len(in_binary):
        print(f"\nAlso {others} {'crate' if others == 1 else 'crates'} only tests use, not in the program.")


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8", newline="\n")
    main()
