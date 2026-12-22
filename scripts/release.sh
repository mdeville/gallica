#!/usr/bin/env bash
# Builds the release binaries and publishes them as a GitHub release.
#
#   scripts/release.sh [options] [TAG]
#
# TAG defaults to v<version>, the workspace version in Cargo.toml. The release
# is created if the tag has none yet, with notes generated from the commits;
# otherwise the binaries are added to it, replacing those of the same name.
#
#   --draft          create the release as a draft, to check it before publishing
#   --windows-only   skip the native binaries (see below)
#   --native-only    skip the Windows binaries
#   --dry-run        build and name the files, but publish nothing
#   -h, --help       show this help
#
# What is built depends on the machine: the Windows binaries are cross compiled
# from Linux only, and the native ones are for the system the script runs on.
# Run it once per system to complete a release.
#
# The tools come from the dev shell of the flake, which the script enters by
# itself. The Windows and macOS binaries are nix packages. The Linux ones are
# built with cargo-zigbuild against an old glibc (2.28), so that they run on
# ordinary distributions: those of nix only run where /nix/store exists.
set -euo pipefail

usage() { sed -n '2,/^set -euo/{/^set -euo/d;s/^# \{0,1\}//;p}' "$0"; }
die() {
  echo "error: $*" >&2
  exit 1
}

draft=false windows_only=false native_only=false dry_run=false tag=
for arg in "$@"; do
  case "$arg" in
    --draft) draft=true ;;
    --windows-only) windows_only=true ;;
    --native-only) native_only=true ;;
    --dry-run) dry_run=true ;;
    -h | --help)
      usage
      exit 0
      ;;
    -*) die "unknown option $arg (see --help)" ;;
    *)
      [ -z "$tag" ] || die "more than one tag given"
      tag=$arg
      ;;
  esac
done

$windows_only && $native_only && die "--windows-only and --native-only leave nothing to build"

cd "$(dirname "${BASH_SOURCE[0]}")/.."
command -v nix >/dev/null || die "nix is not installed"
if [ -z "${GALLICA_RELEASE_SHELL:-}" ]; then
  GALLICA_RELEASE_SHELL=1 exec nix develop --command bash scripts/release.sh "$@"
fi

version=$(nix eval --raw --impure --expr \
  '(builtins.fromTOML (builtins.readFile ./Cargo.toml)).workspace.package.version')
tag=${tag:-v$version}
system=$(nix eval --raw --impure --expr builtins.currentSystem)
commit=$(git rev-parse HEAD)

# The binaries must be those of the commit the tag points at.
if [ -n "$(git status --porcelain)" ]; then
  $dry_run || die "the working tree has uncommitted changes; commit them first"
  echo "warning: uncommitted changes, the binaries are not those of ${commit:0:9}" >&2
fi
if ! $dry_run; then
  gh auth status >/dev/null 2>&1 || die "gh is not logged in; run: gh auth login"
  if tagged=$(git rev-parse -q --verify "refs/tags/$tag^{commit}"); then
    [ "$tagged" = "$commit" ] ||
      die "tag $tag points at ${tagged:0:9}, not at HEAD (${commit:0:9})"
  fi
  [ -n "$(git branch -r --contains "$commit")" ] ||
    die "HEAD (${commit:0:9}) is not on the remote; push it first"
fi

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT

# nix_build PACKAGE BINARY ASSET: stages a binary of a flake package.
nix_build() {
  echo "building $1 with nix" >&2
  local out
  out=$(nix build ".#$1" --no-link --print-out-paths)
  [ -f "$out/bin/$2" ] || die "$1 has no bin/$2"
  install -m 755 "$out/bin/$2" "$stage/$3"
}

# Stages the Linux binaries, linked against the glibc of old distributions.
glibc=2.28
zig_build() {
  echo "building the Linux binaries with cargo-zigbuild" >&2
  local target=${system%-linux}-unknown-linux-gnu dir=target/portable
  # Panic messages carry source paths: keep those of this machine out of them.
  local flags=(
    "--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo"
    "--remap-path-prefix=$(rustc --print sysroot)=/rust"
    "--remap-path-prefix=$PWD=/gallica"
  )
  # Without pkg-config, x11-dl does not record where nix keeps the X11
  # libraries and loads those of the system by name.
  PKG_CONFIG=false RUSTFLAGS="${flags[*]}" \
    cargo zigbuild --release --locked --target "$target.$glibc" --target-dir "$dir" \
    -p gallica-tui -p gallica-gui
  local binary built
  for binary in gallica gallica-gui; do
    built=$dir/$target/release/$binary
    [ -f "$built" ] || die "cargo did not build $binary"
    if grep -q /nix/store "$built"; then
      die "$binary refers to /nix/store"
    fi
    install -m 755 "$built" "$stage/$binary-$version-linux-${system%-linux}"
  done
}

case "$system" in
  *-linux)
    if ! $native_only; then
      nix_build gallica-tui-windows gallica.exe "gallica-$version-windows-x86_64.exe"
      nix_build gallica-gui-windows gallica-gui.exe "gallica-gui-$version-windows-x86_64.exe"
    fi
    $windows_only || zig_build
    ;;
  *)
    $windows_only && die "the Windows binaries are built from Linux only"
    nix_build gallica-tui gallica "gallica-$version-$system"
    nix_build gallica-gui gallica-gui "gallica-gui-$version-$system"
    ;;
esac

# One checksum file per system, so that a run on another one adds to the
# release without replacing it.
(cd "$stage" && sha256sum -- * >"SHA256SUMS-$system.txt")
echo >&2
cat "$stage/SHA256SUMS-$system.txt"
echo >&2

if $dry_run; then
  echo "dry run: nothing published for $tag" >&2
  exit 0
fi

if gh release view "$tag" >/dev/null 2>&1; then
  gh release upload "$tag" "$stage"/* --clobber
else
  create=(gh release create "$tag" --target "$commit" --title "$tag" --generate-notes)
  $draft && create+=(--draft)
  "${create[@]}" "$stage"/*
fi
gh release view "$tag" --json url --jq .url
