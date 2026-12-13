#!/usr/bin/env bash
# Builds a scratch copy of an ac-decomp checkout and plays it in Dolphin.
# See docs/in-game-testing.md.
set -euo pipefail
shopt -s failglob extglob nocaseglob

repo=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
root="$repo/target/ingame"
decomp="$root/decomp"
disc="$root/disc"
user="$root/user"
dolphin="$root/dolphin"
version=GAFE01_00

usage() {
    cat <<EOF
Usage: $0 decomp [DECOMP]
       $0 build [STARTER...]
       $0 play

decomp  Clone DECOMP (default: \$MINT_AC_DECOMP) to target/ingame/decomp,
        replacing any earlier copy, with the disc image in its orig/$version
        linked in and its assets extracted.
build   Build that copy as non-matching, with --starters STARTER,... when
        given, put the build on a copy of the disc in target/ingame/disc, and
        link Dolphin for play.
play    Start Dolphin on that disc, with its user folder in target/ingame/user.
EOF
}

fatal_usage() {
    if (($# > 0)); then
        printf '%s\n\n' "$*" >&2
    fi
    usage >&2
    exit 2
}

fatal() {
    printf '%s\n' "$*" >&2
    exit 1
}

# Replace directory $2 with $1. An interruption leaves $2 or $2.old whole.
replace_dir() {
    rm -rf -- "$2.old"
    if [[ -e $2 ]]; then
        mv -T -- "$2" "$2.old"
    fi
    mv -T -- "$1" "$2"
    rm -rf -- "$2.old"
}

# Print the one disc image in directory $1.
disc_image() {
    local images
    shopt -u failglob
    shopt -s nullglob
    images=("$1"/*.@(iso|gcm|ciso|gcz|rvz|wia|wbfs))
    shopt -u nullglob
    shopt -s failglob
    ((${#images[@]} == 1)) || fatal "expected one disc image in $1, found ${#images[@]}"
    [[ -f ${images[0]} ]] || fatal "${images[0]} is missing or a broken link"
    printf '%s\n' "${images[0]}"
}

# Hold the lock on target/ingame until exit, and in Dolphin after exec, so
# nothing replaces the copy or the disc while either is in use.
lock() {
    mkdir -p -- "$root"
    exec {lock_fd}>"$root/lock"
    flock --nonblock "$lock_fd" || fatal "Dolphin or a build is using $root; close it first"
}

print_command() {
    printf 'command --'
    printf ' %q' "$@"
    printf '\n'
}

cmd_decomp() {
    (($# <= 1)) || fatal_usage "decomp takes one checkout"
    local src=${1:-${MINT_AC_DECOMP:-}}
    [[ -n $src ]] || fatal_usage "pass an ac-decomp checkout, or set MINT_AC_DECOMP to one"
    src=$(realpath -- "$src")
    [[ $src != "$(realpath -m -- "$decomp")" ]] || fatal_usage "DECOMP is the scratch copy itself; pass the checkout it came from"
    local image
    image=$(disc_image "$src/orig/$version")
    lock
    if [[ -n $(git -C "$src" status --porcelain) ]]; then
        printf 'note: the copy is of HEAD; uncommitted changes in %s are left out\n' "$src" >&2
    fi
    if [[ -d $decomp && -n $(git -C "$decomp" status --porcelain) ]]; then
        printf 'note: replacing %s drops what was exported into it\n' "$decomp" >&2
    fi
    # Set up the copy beside the old one, which it replaces only once ready.
    local new="$decomp.tmp"
    rm -rf -- "$new"
    mkdir -p -- "$root"
    git clone --quiet -- "$src" "$new"
    # The copy extracts what it needs from the image into its own orig.
    ln -s -- "$image" "$new/orig/$version/"
    # The app reads the assets that pre-compile extracts.
    (
        cd -- "$new"
        set -x
        nix develop --command bash -c 'just configure "$@" && ninja pre-compile' bash --version "$version" --non-matching
    )
    replace_dir "$new" "$decomp"
    printf 'Open %s in mint-rabbit (--decomp or File > Open decomp...) and export there.\n' "$decomp"
}

cmd_build() {
    [[ -d $decomp ]] || fatal "no scratch decomp; run: $0 decomp [DECOMP]"
    lock
    local configure=(--version "$version" --non-matching)
    if (($# > 0)); then
        local starters
        printf -v starters '%s,' "$@"
        configure+=(--starters "${starters%,}")
    fi
    (
        cd -- "$decomp"
        set -x
        nix develop --command bash -c 'just configure "$@" && just build' bash "${configure[@]}"
    )

    # A link to Dolphin from this flake's nixpkgs, which play runs without Nix.
    nix build --out-link "$dolphin" --inputs-from "$repo" nixpkgs#dolphin-emu
    local image
    image=$(disc_image "$decomp/orig/$version")
    # Make the disc beside the old one, which it replaces only once complete.
    local new="$disc.tmp"
    rm -rf -- "$new"
    "$dolphin/bin/dolphin-tool" extract --quiet --input "$image" --output "$new"
    cp -- "$decomp/build/$version/static.dol" "$new/sys/main.dol"
    cp -- "$decomp/build/$version/foresta/foresta.rel.szs" "$new/files/foresta.rel.szs"
    replace_dir "$new" "$disc"
    printf 'Built %s\n' "$disc"
}

cmd_play() {
    (($# == 0)) || fatal_usage "play takes no arguments"
    lock
    [[ -f $disc/sys/main.dol && -x $dolphin/bin/dolphin-emu ]] || fatal "no disc or Dolphin link; run: $0 build [STARTER...]"
    mkdir -p -- "$user/Config"
    cp -- "$repo/scripts/ingame/Dolphin.ini" "$repo/scripts/ingame/GCPadNew.ini" "$user/Config/"
    local cmd=("$dolphin/bin/dolphin-emu" "--user=$user" --batch "--exec=$disc/sys/main.dol")
    print_command "${cmd[@]}" >&2
    exec "${cmd[@]}"
}

(($# > 0)) || fatal_usage
case $1 in
-h | --help) usage ;;
decomp | build | play)
    sub=$1
    shift
    "cmd_$sub" "$@"
    ;;
*) fatal_usage "unknown command: $1" ;;
esac
