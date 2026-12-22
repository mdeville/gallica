# gallica

A bulk downloader for [Gallica](https://gallica.bnf.fr), the digital library of
the Bibliothèque nationale de France, written in Rust.

The project is built in layers:

1. **`crates/gallica`** — a client SDK for the Gallica APIs;
2. **`crates/gallica-core`** — the application core shared by the front ends;
3. **`crates/gallica-tui`** and **`crates/gallica-gui`** — the command line and
   terminal UI, and the cross-platform desktop GUI.

## The applications

| Binary | Crate | What it is |
|---|---|---|
| `gallica` | `crates/gallica-tui` | headless commands (`info`, `plan`, `download`), the MCP server (`mcp`) and the terminal UI (`tui`, also the default) |
| `gallica-gui` | `crates/gallica-gui` | the desktop GUI (egui/eframe) |

Both are thin front ends over `crates/gallica-core`, the UI-agnostic
application core (state, actions, events, a pure reducer and an engine running
the SDK on tokio). The design is described in [docs/SPEC.md](docs/SPEC.md).

```sh
# What is it?
gallica info https://gallica.bnf.fr/ark:/12148/cb327110547/

# What would a download fetch, and what would it cost under the BnF quotas?
gallica plan https://gallica.bnf.fr/ark:/12148/cb327110547/ --years 1921-1925

# Download (highres previews by default; --variant full needs --yes)
gallica download https://gallica.bnf.fr/ark:/12148/cb327110547/ \
    --years 1921-1925 --out ~/Gallica --contact you@example.org

# Find something to download: one page of the catalogue, with the ARKs
gallica search belles images --kind periodical --years 1900-1930
gallica search --title "petit journal" --author hugo --start 21

# Where does a document mention something? (pages with an excerpt)
gallica search-text bpt6k961263c exposition coloniale

# Interactive
gallica tui
gallica-gui
```

Both interfaces search the catalogue too: `/` in the terminal UI, the Search
button in the GUI. Taking a result makes it the target.

Files land in `<out>/<ark> - <title>/<year>/<date> <ark>/f0001.jpg` with a
`metadata.json` per issue and a `done.json` marker; running the same target
again resumes without re-requesting finished issues. With another image variant,
the new images replace the previous ones of an issue once they are all there.

Settings (contact address, output folder, image variant, quotas) are read from
`config.toml` in the platform configuration directory
(`~/.config/gallica/config.toml` on Linux), or the file given with `--config`.
The terminal UI and the GUI save the changes made in them there. `GALLICA_*`
environment variables override the file, e.g. `GALLICA_CONTACT=you@example.org`
(use `__` for nested keys), and command line flags override both; neither is
saved. A quota left out keeps the BnF's figure, so
`GALLICA_QUOTAS__DOCUMENT_TEXTS_PER_MINUTE=10` changes that one only;
`unlimited` lifts a limit.

The applications speak English, Chinese (简体中文), Hindi, Spanish, French,
Portuguese, Russian, Indonesian and German. They take the language of the
system; `--lang fr`, `language = "fr"` in the settings or `GALLICA_LANGUAGE`
name another, as do the Language menu of the GUI and `L` in the terminal UI.
The help of the command line (`--help`), the diagnostics of `-v` and what the
MCP tools describe stay in English. For Chinese and Hindi the GUI borrows a
font from the system.

### For AI assistants

`gallica mcp` is a [Model Context Protocol](https://modelcontextprotocol.io)
server. Its tools are `search` (the catalogue: words, title, author, kind of
document, years, or a CQL query), `search_text` (the text of one document) and
the headless commands: `info`, `plan` and `download`, which reports progress,
stops when the request is cancelled and resumes like the command does. The settings and flags of the command line are the defaults
of the tools, which can choose the years, the number of issues and the image
variant for one call. Calls run one at a time against the same quotas, whatever
the number of clients.

Without options it serves one client on standard input and output, for a client
that starts servers from a command:

```json
{ "mcpServers": { "gallica": { "command": "gallica", "args": ["mcp", "--contact", "you@example.org"] } } }
```

With `--listen` it serves over HTTP (the Streamable HTTP transport) at `/mcp`,
for clients on other machines. With a bearer token of 16 characters at least in
`GALLICA_MCP_TOKEN` or in `--token-file`, every request must carry it. Without
one the server starts all the same, says so, and answers whoever reaches it:
set a token for anything but a trial on the local machine.

```sh
export GALLICA_MCP_TOKEN="$(openssl rand -hex 32)"
gallica mcp --listen 127.0.0.1:8080 --allowed-host gallica.example.org \
    --contact you@example.org --out /srv/gallica
```

```json
{ "mcpServers": { "gallica": { "type": "http", "url": "https://gallica.example.org/mcp",
    "headers": { "Authorization": "Bearer <token>" } } } }
```

The GUI starts the same HTTP server from File > Start MCP server, on
`127.0.0.1:8377` unless `mcp_listen` in the settings (or `GALLICA_MCP_LISTEN`)
says otherwise. It shares the quotas of the application, takes the settings of
the moment as defaults, and stops with Stop MCP server or with the application.

The server speaks plain HTTP: put a reverse proxy with TLS in front of it
before it is reached from another machine, or the token travels in clear.
`--allowed-host` names the host clients use (the one of the proxy); requests
for any other name than a local one are refused. Over HTTP the files go to the
output folder of the server, which the clients cannot change.

## The SDK

The `gallica` crate wraps the public BnF APIs documented on
[api.bnf.fr](https://api.bnf.fr/fr/recherche?f%5B0%5D=categories%3A1158), at
the addresses of the API gateway, `openapi.bnf.fr`, they
[moved to](https://api.bnf.fr/fr/migrer-vers-les-nouveaux-points-dacces-gallica):

| API | Module | What it gives you |
|-----|--------|-------------------|
| [Document](https://api.bnf.fr/fr/metadonnees-et-structure-des-documents-gallica) and [text](https://api.bnf.fr/fr/rechercher-et-recuperer-le-texte-des-documents-gallica) | `document` | `Issues` (years and issues of a periodical), `OAIRecord` (bibliographic record), `Pagination` (views of a document), `ContentSearch` (full text search inside a document), `Toc`, plain text (`texteBrut`), ALTO OCR, PDF and preview images |
| [Search](https://api.bnf.fr/fr/rechercher-des-documents-dans-gallica) | `sru` | SRU 1.2 searches with CQL queries, paging, and a small CQL builder |
| [IIIF](https://api.bnf.fr/fr/acceder-aux-images-et-aux-manifestes-iiif-de-gallica) | `iiif` | Image API 3 URLs (region, size, rotation, quality, format), `info.json`, Presentation 3 manifests, image download |

On top of those, `collection` resolves any Gallica URL or ARK into either a
periodical or a document, enumerates the issues of a periodical and the views
of a document; `download` streams files to disk through a temporary file.

The PDF export is the one service the gateway does not offer: `pdf_url` still
points at `gallica.bnf.fr`.

The client throttles requests (400 ms apart by default), bounds concurrent
downloads (2 by default) and retries transient failures (HTTP 429/5xx,
timeouts, connections dropped halfway) with exponential backoff, honouring
`Retry-After`: beyond 15 minutes it gives up instead. It also enforces
the [usage quotas published by the BnF](https://api.bnf.fr/fr/conditions-dutilisation-et-quotas-des-api-gallica)
on its own side, per minute: 150 requests in all, 10 searches, 50 preview
images, 6 whole `texteBrut` exports and 20 of a single view, 6 ALTO files,
5 IIIF manifests, 100 `info.json`, and 100 IIIF images within 15 MB.
See `Quotas` to adjust them.

How page images are fetched is a single choice, `ImageVariant`: the
`highres` preview by default (about 1024×1536 px, 50 per minute), an IIIF image
of a given width (1500 px at most), or the largest image IIIF serves as an
explicit opt-in. That one is half the master resolution, about 1.5 MB for a
newspaper page, so 15 MB per minute means some 10 pages per minute: the
gateway no longer serves a whole page at master resolution.
`Quotas::minimum_duration` and `Quotas::minimum_transfer_duration` estimate
the time a download needs under those limits.

```rust
use gallica::{Client, Resource, iiif::ImageRequest, download::DownloadOptions};

let client = Client::builder()
    .user_agent("my-downloader/0.1 (contact@example.org)")
    .build()?;

match Resource::parse("https://gallica.bnf.fr/ark:/12148/cb327110547/")? {
    Resource::Periodical { ark } => {
        for issue in client.periodical_issues(&ark, Some(1900..=1901)).await? {
            println!("{} {:?} {}", issue.ark, issue.date(), issue.label);
        }
    }
    Resource::Document { ark, .. } => {
        for view in client.document_views(&ark).await? {
            let path = format!("{}/f{}.jpg", ark.name(), view.view);
            client.download_iiif_image(&ark, view.view, &ImageRequest::full(), &path, &DownloadOptions::new()).await?;
        }
    }
}
```

Accepted inputs include bare names (`bpt6k961287k`), identifiers
(`ark:/12148/cb327110547/date`) and Gallica URLs with any qualifier
(`.../bpt6k961287k/f3.item.zoom?rk=...`, `.../bpt6k961287k.texteBrut`, IIIF
image URLs). Names starting with `cb` are periodical titles.

### Try it

```sh
cargo run --example inspect -- https://gallica.bnf.fr/ark:/12148/cb327110547/
cargo run --example inspect -- https://gallica.bnf.fr/ark:/12148/bpt6k961287k --download
```

## Building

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

## Being a good citizen

Gallica is a public service. Keep the default throttling, identify your
client with a `User-Agent` that includes a way to contact you, and read the
[conditions of use](https://gallica.bnf.fr/html/und/conditions-dutilisation-des-contenus-de-gallica).
