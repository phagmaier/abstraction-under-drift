#!/usr/bin/env sh
# Assemble the §18.5 reproducibility bundle.
#
# The bundle is the *frozen inputs* needed to reproduce every result, not the
# regenerable outputs. Large deterministic artifacts (`runs/`, the 3.7 MB core
# `benchmarks/manifest/`) are gitignored and deliberately excluded: they are
# rebuilt bit-for-bit from these inputs with the commands in
# `docs/reproducibility_bundle.md`. What ships is exactly the git-tracked set —
# source, `Cargo.lock` (pinned deps), frozen configs, the small tracked
# manifests/audits, the enumeration contract, the preregistration, and the
# result write-ups — captured from the current working tree so uncommitted
# edits are included.
#
# Output: dist/aud-repro-bundle-<shortcommit>[-dirty].tar.gz with a top-level
# SHA256SUMS over every bundled file. Deterministic given a clean tree.
#
# Usage: sh scripts/make_repro_bundle.sh
set -eu

ROOT=$(git rev-parse --show-toplevel)
cd "$ROOT"

COMMIT=$(git rev-parse --short HEAD)
if ! git diff --quiet || ! git diff --cached --quiet; then
    DIRTY="-dirty"
else
    DIRTY=""
fi

STAMP="$COMMIT$DIRTY"
DIST="$ROOT/dist"
STAGE="$DIST/aud-repro-bundle-$STAMP"
TARBALL="$DIST/aud-repro-bundle-$STAMP.tar.gz"

rm -rf "$STAGE" "$TARBALL"
mkdir -p "$STAGE"

# Tracked files only: git ls-files already honours .gitignore, so target/,
# runs/, and the core benchmarks/manifest/ are excluded automatically.
git ls-files -z | while IFS= read -r -d '' f; do
    mkdir -p "$STAGE/$(dirname "$f")"
    cp -p "$f" "$STAGE/$f"
done

# Record provenance of the bundle itself.
{
    echo "bundle_commit=$(git rev-parse HEAD)"
    echo "bundle_commit_short=$STAMP"
    echo "built=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
    echo "file_count=$(git ls-files | wc -l | tr -d ' ')"
} > "$STAGE/BUNDLE_PROVENANCE.txt"

# One SHA256SUMS over every bundled file (excluding the sums file itself).
# Null-delimited throughout so paths with spaces (e.g. the spec doc) are safe.
( cd "$STAGE" && find . -type f ! -name SHA256SUMS -print0 | LC_ALL=C sort -z \
    | xargs -0 sha256sum > SHA256SUMS )

( cd "$DIST" && tar -czf "$TARBALL" "aud-repro-bundle-$STAMP" )

echo "Bundle:   $TARBALL"
echo "Staged:   $STAGE"
echo "Files:    $(git ls-files | wc -l | tr -d ' ') tracked + BUNDLE_PROVENANCE.txt + SHA256SUMS"
echo "Verify:   ( cd $STAGE && sha256sum -c SHA256SUMS )"
