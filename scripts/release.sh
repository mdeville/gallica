#!/usr/bin/env bash
# Builds the release binaries with nix and publishes them as a GitHub release.
#
#   scripts/release.sh [options] [TAG]
#
# TAG defaults to v<version>, the workspace version in Cargo.toml. The release
# is created if the tag has none yet, with notes generated from the commits;
# otherwise the binaries are added to it, replacing those of the same name.
#
#   --draft          create the release as a draft, to check it before publishing
#   --windows-only   skip the native binaries (see below)
#   --dry-run        build and name the files, but publish nothing
#   -h, --help       show this help
#
# What is built depends on the machine: the Windows binaries are cross compiled
# from Linux only, and the native ones are for the system the script runs on.
# Run it once per system to complete a release.
#
# The native Linux binaries are linked against libraries in /nix/store: they
# run where nix is installed, not on an ordinary distribution. Their file
# names say so (-nix).
set -euo pipefail

usage() { sed -n '2,/^set -euo/{/^set -euo/d;s/^# \{0,1\}//;p}' "$0"; }
die() {
  echo "error: $*" >&2
  exit 1
}

draft=false windows_only=false dry_run=false tag=
for arg in "$@"; do
  case "$arg" in
    --draft) draft=true ;;
    --windows-only) windows_only=true ;;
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

cd "$(git -C "$(dirname "$0")" rev-parse --show-toplevel)"
for tool in nix gh git; do
  command -v "$tool" >/dev/null || die "$tool is not installed"
done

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

# Flake package, binary inside it, name of the release file.
builds=()
case "$system" in
  *-linux)
    builds+=(
      "gallica-tui-windows gallica.exe gallica-$version-windows-x86_64.exe"
      "gallica-gui-windows gallica-gui.exe gallica-gui-$version-windows-x86_64.exe"
    )
    suffix=$system-nix
    ;;
  *)
    $windows_only && die "the Windows binaries are built from Linux only"
    suffix=$system
    ;;
esac
if ! $windows_only; then
  builds+=(
    "gallica-tui gallica gallica-$version-$suffix"
    "gallica-gui gallica-gui gallica-gui-$version-$suffix"
  )
fi

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT

for build in "${builds[@]}"; do
  read -r package binary asset <<<"$build"
  echo "building $package" >&2
  out=$(nix build ".#$package" --no-link --print-out-paths)
  [ -f "$out/bin/$binary" ] || die "$package has no bin/$binary"
  install -m 755 "$out/bin/$binary" "$stage/$asset"
done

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
