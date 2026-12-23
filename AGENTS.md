# AGENTS.md

Bulk downloader for Gallica (the BnF's digital library). `README.md` covers
usage, `CONTRIBUTING.md` building and releasing, `docs/SPEC.md` the
application design. `docs/SPEC-LIBRARY.md` specifies a research library: the
index, keyword search, annotations and collections are implemented
(`gallica_core::library`, `gallica library`, `gallica-gui/src/library`), the AI
analysis is not. The spec's code blocks are sketches: where they differ from
the code, the code is right. `crates/gallica-gui/DESIGN.md` says how the GUI
looks and which component to use: read it before changing the GUI, and update
it with the components.

## Commands

Tools come from the Nix dev shell. Outside it (no direnv), prefix commands with
`nix develop --command`.

- `just check`: formatting, clippy with warnings denied, tests, shellcheck. Must pass before a commit.
- `just fmt`: format the Rust and Nix files.
- `just clean`: remove the cargo `target` folder and the `result` links of Nix.
- `just test -p gallica-core pause`: arguments go to `cargo test --workspace`.
- `just tui info <ark>`, `just gui`: run the applications. These contact the real BnF servers.
- `just mcp`: run the MCP server on stdin and stdout, or over HTTP with `--listen` and
  `GALLICA_MCP_TOKEN`. Its tools contact the real BnF servers.

`just release` publishes a GitHub release. Never run it unless asked;
`just release-dry-run` only builds. Releases are normally made by the
`Release` workflow (release-plz), when its release pull request is merged:
see "Releasing" in `CONTRIBUTING.md`.

Pull requests are squashed and their title is a conventional commit
(`feat: ..`, `fix: ..`, `chore: ..`), written for users: it becomes an entry
of `CHANGELOG.md`. Do not edit the version or the changelog by hand outside
the release pull request.

## Never load the BnF servers

- Tests must not touch the network. Use `wiremock` and point the client at it
  with `base_url`.
- Do not run `info`, `plan`, `download` or the `inspect` example against the
  real service to check a change unless asked.
- Do not raise or bypass the default quotas, throttling or retry policy. The
  limits in `Quotas::bnf()` are the ones the BnF publishes. `Quotas::unlimited()`
  is for mock servers.
- A new endpoint needs the right `QuotaClass`, and a new class if the BnF gives
  it its own limit.

## Architecture

`gallica` (SDK) ← `gallica-core` (application logic) ← `gallica-tui` (binary
`gallica`: headless commands and terminal UI) and `gallica-gui`. `gallica-mcp`
is the MCP server, a library over the core that both binaries start.

- Front ends, `gallica-mcp` included, depend on `gallica-core` for Gallica.
  They use SDK types through its `gallica_core::gallica` re-export and never
  make SDK calls.
- `App::update(Action)` and `App::apply(Event)` are state transitions without
  I/O that return `Command`s. `Engine` executes those and sends `Event`s back.
  I/O belongs in the engine.
- Behaviour goes in the core, so that all front ends get it. Front ends draw
  `AppState` and emit `Action`s. A new user-facing option usually needs the
  settings, the headless flags, the TUI and the GUI.
- Text shown to the user goes through `t!` (rust-i18n), written in English,
  with its translation added to every `locales/*.yml` of the crate: the test
  `the_translations_are_complete` fails otherwise. Words that are parsed back
  (variant names, `--kind` values) and `tracing` diagnostics are not translated.
- Tests must not change the language (`lang::set`, `lang::apply`): it is global
  to the process and the other tests compare English text. Ask for one message
  with `t!(.., locale = "fr")`, or use a test binary with a single test, as
  `crates/gallica-tui/tests/language.rs` does.
- Log through `tracing`, or `App::log` for messages meant for the user. During a run, direct
  printing corrupts the terminal UI and the progress bars.

Behaviour to preserve:

- Re-running a target resumes it: existing images are skipped, and an issue with
  a matching `done.json` costs no request. Changing the output layout or
  `done.json` breaks this for existing downloads.
- `library.sqlite` holds what the user wrote (tags, notes, collections): a scan
  rebuilds the rest and never deletes those. Only `library/store.rs` knows the
  database. A released migration is never edited, another one is added.
- HTTP 403 means blocked and stops the run. 429 is a quota and is retried.
- Headless exit codes: 0 success, 1 some items failed, 2 bad arguments, 3 blocked.

## Tests

- Unit tests sit beside the code; integration tests are in `crates/*/tests`.
- `crates/gallica/tests/fixtures` has three sets: `gateway/` (saved from the
  current API, `openapi.bnf.fr`), `real/` (saved from `gallica.bnf.fr` before
  the migration) and the top-level files (written from the documentation). Do
  not edit the saved answers to make a test pass.
- The core and TUI tests read the SDK's fixtures by relative path.
  `nix/crate2nix.nix` copies them in for `nix flake check`; update it if another
  crate needs them.
- The tests of `gallica-mcp` over a mock Gallica are in `crates/gallica-tui/tests/mcp.rs`,
  beside the mock they share with the headless tests.
- The TUI is tested with ratatui's `TestBackend`. The library
  of the GUI is tested by clicking through it with `egui_kittest`. The rest of
  the GUI has almost no tests: say so when a GUI change has not been checked by
  eye.

## Dependencies and packaging

- Declare dependency versions in the root `[workspace.dependencies]` and use
  `.workspace = true` in the crates. The release version is the workspace
  `version`.
- Only the SDK (`crates/gallica`) is published to crates.io: its public API
  follows semver, and it must build with the `rust-version` of its
  `Cargo.toml` (`nix develop .#msrv --command cargo check -p gallica`). The
  other crates have `publish = false`.
- Nix flakes only see files known to git: `git add` new files before `nix build`.
- Libraries loaded at run time (GL, Wayland, X11, dbus) are listed in
  `nix/libs.nix`. A GUI dependency that loads another one needs it there.
- The binaries also ship for Windows and macOS, so avoid Linux-only code
  without a fallback.
