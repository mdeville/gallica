# Contributing

## Development

With Nix (flakes), `nix develop` gives a shell with the toolchain pinned by
`rust-toolchain.toml` through [rust-overlay](https://github.com/oxalica/rust-overlay);
`nix build` builds the command line and terminal UI (`gallica`),
`nix build .#gallica-gui` the desktop GUI, and `nix flake check` runs every
crate's tests. These native builds use [crate2nix](https://github.com/nix-community/crate2nix)
(one derivation per crate) through import from derivation, so `nix flake show`
lists them as omitted unless `--allow-import-from-derivation` is given. From Linux,
`nix build .#gallica-tui-windows` and `.#gallica-gui-windows` cross compile
self-contained Windows x86_64 executables (MinGW, plain cargo build, tests not
run). `scripts/release.sh` builds the release binaries and publishes them on
GitHub (`--dry-run` to only build); its Linux binaries run without Nix, on
glibc 2.28 or later. Without Nix, any recent stable Rust (edition 2024) works:

```sh
cargo build
cargo test
```

The common tasks are in the `justfile`: `just` lists them, `just check` runs
the formatting, lint and test checks, and `just deny` checks the dependencies
(advisories, licences). The Nix shell provides the tools. CI runs both, and the
tests on Windows and macOS.

Tests run against a local mock server; nothing talks to the BnF.

`scripts/demo-gif.py ~/Gallica target/demo.gif` records a GIF of the library of
the GUI on a folder of downloads, which it only reads. It runs on Linux, inside
the dev shell, and needs `Xvfb` and `ffmpeg`, which the shell does not provide.

## Releasing

Releases are made by [release-plz](https://release-plz.dev), from the
`Release` workflow, on every push to `main`:

1. It opens or updates a release pull request, with the next version of the
   workspace in `Cargo.toml` and `Cargo.lock` and the new section of
   [`CHANGELOG.md`](CHANGELOG.md), written from the commits since the last
   release. [cargo-semver-checks](https://github.com/obi1kenobi/cargo-semver-checks)
   compares the public API of the SDK with the last release: a break makes the
   next version a breaking one (`0.3.x` to `0.4.0`), anything else a patch.
2. Merging that pull request releases: once the checks of the CI pass on
   `main`, the workflow publishes the SDK to
   [crates.io](https://crates.io/crates/gallica), tags the commit `v<version>`
   and creates the GitHub release. It then builds the applications for Linux
   (x86_64 and aarch64), Windows and macOS with `scripts/release.sh`, and adds
   them to the release.

The crates share one version. Only the SDK is on crates.io: the applications
are released as binaries.

The changelog entries are the titles of the pull requests, so write them for
users. A title is a [conventional commit](https://www.conventionalcommits.org),
which the `Pull request title` workflow checks: `feat: ..` goes under Added,
`fix: ..` under Fixed, and `build`, `chore`, `ci` and `test` are left out of
the changelog. Edit the release pull request to reword an entry or to choose
another version, for example a minor one for a new feature of the
applications.

Publishing uses crates.io
[trusted publishing](https://crates.io/docs/trusted-publishing), so the
repository holds no token. [Renovate](.github/renovate.json5) keeps the
dependencies, the lock files and the GitHub Actions up to date.
