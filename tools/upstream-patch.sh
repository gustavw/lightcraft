#!/bin/bash
# What this fork adds to LightCraft, as patches for another version of it.
#
#   tools/upstream-patch.sh make FOLDER              write the patches to a new or empty FOLDER
#   tools/upstream-patch.sh apply FOLDER CHECKOUT    apply them to a clean checkout of LightCraft; commits nothing
#   tools/upstream-patch.sh try REF [--check]        do both on a temporary checkout of REF, such as upstream/main,
#                                                    and with --check see whether it compiles
#
# FOLDER gets new-files.patch, and in hooks/ one patch for each file of upstream's that is changed. A hook that doesn't
# fit is merged by git where that can be done, and named where it can't; its file then has conflict marks.
# Only what is committed counts. UPSTREAM names the branch the fork is compared with (upstream/release).
set -euo pipefail

fail() { echo "$1" >&2; exit 2; }
usage() { sed -n '4,7p' "$0" | sed 's/^# *//' >&2; exit 2; }

make_patches() {
    local out=$1 base file
    base=$(git merge-base HEAD "${UPSTREAM:-upstream/release}") || fail "fetch upstream first: git fetch upstream release"
    mkdir -p "$out"
    [ -z "$(ls -A "$out")" ] || fail "$out is not empty"
    mkdir "$out/hooks"
    # (Cargo.lock is not a patch's business: cargo adds what is missing)
    git diff --no-renames --full-index --binary --diff-filter=A "$base" HEAD > "$out/new-files.patch"
    git diff --no-renames --name-only --diff-filter=M "$base" HEAD -- ':!Cargo.lock' | while read -r file; do
        git diff --full-index "$base" HEAD -- "$file" > "$out/hooks/${file//\//__}.patch"
    done
    [ -z "$(git diff --no-renames --name-only --diff-filter=D "$base" HEAD)" ] || fail "the fork deletes files of upstream's, which a patch here doesn't do"
    git diff --no-renames --numstat --diff-filter=M "$base" HEAD -- '*.rs' '*.toml' |
        awk -v base="$(git describe --tags --always "$base")" \
            '{a += $1; d += $2; n++} END {printf "from %s: %d source files of upstream'"'"'s changed, %d lines added and %d taken out\n", base, n, a, d}'
}

apply_patches() {
    local from to patch name fits=0 merged=0 wrong=0
    from=$(cd "$1" && pwd) || exit 2
    to=$2
    [ -f "$from/new-files.patch" ] || fail "$1 has no patches: run make first"
    [ -z "$(git -C "$to" status --porcelain)" ] || fail "$to has changes that are not committed"
    git -C "$to" apply --index --whitespace=nowarn "$from/new-files.patch" || fail "the new files don't fit: nothing was changed"
    for patch in "$from"/hooks/*.patch; do
        name=$(basename "$patch" .patch)
        name=${name//__//}
        if git -C "$to" apply --index "$patch" 2> /dev/null; then
            fits=$((fits + 1))
        elif git -C "$to" apply --3way "$patch" > /dev/null 2>&1; then
            merged=$((merged + 1))
            echo "merged    $name"
        else
            wrong=$((wrong + 1))
            echo "CONFLICT  $name"
        fi
    done
    echo "hooks: $fits fit, $merged merged, $wrong to solve by hand"
    [ "$wrong" = 0 ]
}

try_on() {
    local ref=$1 went=0
    # (not local: the trap runs after the function)
    tmp=$(mktemp -d)
    trap 'git worktree remove --force "$tmp/checkout" 2> /dev/null; rm -rf "$tmp"' EXIT
    make_patches "$tmp/patches"
    git worktree add --quiet --detach "$tmp/checkout" "$ref"
    apply_patches "$tmp/patches" "$tmp/checkout" || went=1
    if [ "${2:-}" = --check ] && [ "$went" = 0 ]; then
        (cd "$tmp/checkout" && cargo check -p lightcraft --tests) || went=1
    fi
    return "$went"
}

cd "$(dirname "$0")/.."
case "${1:-}:$#" in
    make:2) make_patches "$2" ;;
    apply:3) apply_patches "$2" "$3" ;;
    try:2) try_on "$2" ;;
    try:3) [ "$3" = --check ] || usage; try_on "$2" "$3" ;;
    *) usage ;;
esac
