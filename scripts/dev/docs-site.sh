#!/usr/bin/env bash
# Build docs.getductus.com into target/site (or $1): the book with mdBook's own search turned off,
# then a Pagefind index of it, which docs/site/search.js puts behind the menu bar's search button.
#
# Why two builds of one book: mdBook's search downloads the whole book's index before its first
# result (5 MB, 0.78 MB gzipped), and Pagefind downloads only what a search needs, but Pagefind
# can't search a page opened from disk. So the site (this script) searches with Pagefind, and the
# offline docs zip (target/book from docs-check.sh, attached to each release) keeps mdBook's search.
#
# Used by docs-versions.sh (once per minor), which docs.yml runs: every docs change builds the site
# and docs-search-check.cjs tries its search; a release tag or a publish from its docs-X.Y branch
# uploads it to Pages. Tools: scripts/dev/docs-tools.sh. Takes 7-10 s on
# WSL's /mnt/d (Pagefind itself under 1 s).
set -euo pipefail
cd "$(dirname "$0")/../.."
export PATH="$HOME/.local/bin:$PATH"
out=$(realpath -m "${1:-target/site}")

rm -rf "$out"
# Every page's title names the version it describes ("Ductus 0.6.0"), as the docs zip's do: the
# site is published from a release tag (or its docs-X.Y branch, made from it), so Cargo.toml says the
# release's version there. Same reading of Cargo.toml as release-version.sh.
version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\([^"]*\)".*/\1/p' Cargo.toml)
[ -n "$version" ] || { echo "no version in Cargo.toml's [workspace.package]" >&2; exit 1; }
# MDBOOK_OUTPUT__HTML__SEARCH__ENABLE is book.toml's output.html.search.enable, for this build only.
MDBOOK_BOOK__TITLE="${MDBOOK_BOOK__TITLE:-Ductus $version}" MDBOOK_OUTPUT__HTML__SEARCH__ENABLE=false \
  mdbook build docs -d "$out" 2>&1 | grep -vE '\[INFO\]' >&2 || true
[ -f "$out/index.html" ] || { echo "the docs site didn't build (mdbook build docs)" >&2; exit 1; }
[ ! -e "$out/searchindex.js" ] || { echo "mdBook's search index is in the site: it should be off here" >&2; exit 1; }
# mdBook's book.js sets an empty `window.onunload` (an old back/forward-cache workaround). Chrome is
# retiring unload handlers, rolled out to some browsers at a time: those log "Permissions policy
# violation: unload is not allowed in this document" on every page, which failed docs.yml's
# no-errors check on 2026-11-26 (the run before, same image, passed). Nothing here needs it.
sed -i '/^window\.onunload = function() { };$/d' "$out/book.js"

# Index each page's own text (its <main>), not the menus around it. print.html (the whole book on
# one page) and 404.html stay out of the results: Pagefind then skips pages without the mark. A
# result's title is the page's own first heading (Pagefind would take the first <h1> anywhere,
# which is the menu bar's "Ductus").
pages=$(find "$out" -name '*.html' ! -name print.html ! -name 404.html ! -name toc.html)
# shellcheck disable=SC2086
sed -i -e '0,/<main>/s//<main data-pagefind-body>/' -e '0,/<h1 id=/s//<h1 data-pagefind-meta="title" id=/' $pages
marked=$(grep -l '<main data-pagefind-body>' $pages | wc -l)

# Guides first, then nuances, then the reference (Todd, 2026-10-31). Left alone, Pagefind ranks short
# pages first, so "retention" listed the CLI and API reference before operate/retention. A page's
# weight scales every word in it, headings too (guides keep Pagefind's 1). Measured over 12 everyday
# words (retention, alerts, tls, ...): an explanation first for 11 (the reference first for 8
# before); a word only the reference has still finds it first (history.md, 0.6.8.3 part B).
weigh() {
  # shellcheck disable=SC2046
  sed -i -e "0,/<main data-pagefind-body>/s//<main data-pagefind-body data-pagefind-weight=\"$2\">/" $(find "$out/$1" -name '*.html')
}
weigh reference 0.1
weigh nuances 0.6

said=$(pagefind --site "$out" 2>&1) || { echo "$said" >&2; exit 1; }
indexed=$(echo "$said" | sed -n 's/^ *Indexed \([0-9]*\) pages$/\1/p')
if [ "$indexed" != "$marked" ]; then
  echo "$said" >&2
  echo "Pagefind indexed ${indexed:-no} pages of the $marked marked for search" >&2
  exit 1
fi
echo "docs site: $out ($marked pages titled \"Ductus $version\", searched with Pagefind $(pagefind --version | cut -d' ' -f2))" >&2
