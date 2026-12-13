#!/bin/sh
# Our copy of Tantivy next to the published one (CHANGES-FROM-TANTIVY.md).
#
#   crates/tantivy/upstream.sh diff             every line of ours in src/ and tests/, against the published version
#   crates/tantivy/upstream.sh test             the tests of Tantivy on our copy, the fail points too
#   crates/tantivy/upstream.sh take 0.28.0      takes a newer version in: a merge of three files for each file (the
#                                               published old one, the published new one, ours). It says which files
#                                               have a conflict (marks in the file). Then: compare the new Cargo.toml
#                                               (printed as a diff of the two published ones) by hand, set BASE and SHA
#                                               below, run `test`, and run the suites of Magpie.
set -eu
BASE=0.27.0
SHA=ad1ebacf6bc124b741ffbfb088f9835cb55e1e2ff57e182e9219e3efa1377b97
here="$(cd "$(dirname "$0")" && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/magpie-tantivy.XXXXXX")"
trap 'rm -rf "$work"' EXIT INT TERM HUP
sum() { if command -v sha256sum > /dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1; }
get() { # <version>: its source in $work/<version>, as crates.io has it
  curl -fsSL -o "$work/$1.crate" "https://static.crates.io/crates/tantivy/tantivy-$1.crate"
  mkdir "$work/$1" && tar xzf "$work/$1.crate" -C "$work/$1" --strip-components=1
}
files() { (cd "$1" && find src tests -type f | LC_ALL=C sort); }

case "${1:-}" in
  diff)
    get $BASE
    [ "$(sum "$work/$BASE.crate")" = $SHA ] || { echo "upstream: tantivy-$BASE.crate is not the one that we copied" >&2; exit 1; }
    mkdir "$work/a" "$work/b"
    for d in src tests; do cp -R "$work/$BASE/$d" "$work/a/"; cp -R "$here/$d" "$work/b/"; done
    (cd "$work" && git diff --no-index --stat --patch a b) || true ;;
  test)
    cd "$here/../.."
    # No --release: two of the tests look for a panic of a debug check.
    cargo test -p magpiedb-tantivy
    cargo test -p magpiedb-tantivy --features failpoints --test failpoints ;;
  take)
    new="${2:?a version of tantivy}"
    get $BASE; get "$new"
    [ "$(sum "$work/$BASE.crate")" = $SHA ] || { echo "upstream: tantivy-$BASE.crate is not the one that we copied" >&2; exit 1; }
    echo "upstream: tantivy-$new.crate has the sha256 $(sum "$work/$new.crate")"
    old="$work/$BASE" new="$work/$new" conflicts=0
    { files "$old"; files "$new"; files "$here"; } | LC_ALL=C sort -u > "$work/all"
    while IFS= read -r f; do
      if [ ! -e "$old/$f" ] && [ ! -e "$here/$f" ]; then
        mkdir -p "$(dirname "$here/$f")" && cp "$new/$f" "$here/$f"; echo "new      $f"
      elif [ ! -e "$new/$f" ] && [ -e "$old/$f" ] && [ -e "$here/$f" ]; then
        if cmp -s "$old/$f" "$here/$f"; then rm "$here/$f"; echo "gone     $f"; else echo "CONFLICT $f: gone upstream, changed by us"; conflicts=1; fi
      elif [ -e "$new/$f" ] && [ -e "$here/$f" ] && ! cmp -s "$new/$f" "$here/$f"; then
        if [ ! -e "$old/$f" ]; then echo "CONFLICT $f: new upstream and new from us"; conflicts=1; continue; fi
        if cmp -s "$old/$f" "$here/$f"; then cp "$new/$f" "$here/$f"; echo "taken    $f"
        elif cmp -s "$old/$f" "$new/$f"; then echo "ours     $f"
        elif git merge-file -L ours -L "$BASE" -L new "$here/$f" "$old/$f" "$new/$f"; then echo "merged   $f"
        else echo "CONFLICT $f"; conflicts=1; fi
      fi
    done < "$work/all"
    cp "$new/LICENSE" "$new/AUTHORS" "$here/"
    echo "upstream: the change of Cargo.toml between the two published versions:"
    diff -u "$old/Cargo.toml.orig" "$new/Cargo.toml.orig" || true
    [ $conflicts = 0 ] || { echo "upstream: conflicts above" >&2; exit 1; } ;;
  *) sed -n '2,12p' "$0"; exit 2 ;;
esac
