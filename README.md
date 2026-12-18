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
| `gallica` | `crates/gallica-tui` | headless commands (`info`, `plan`, `download`) and the terminal UI (`tui`, also the default) |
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

# Interactive
gallica tui
gallica-gui
```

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

## Being a good citizen

Gallica is a public service. Keep the default throttling, identify your
client with a `User-Agent` that includes a way to contact you, and read the
[conditions of use](https://gallica.bnf.fr/html/und/conditions-dutilisation-des-contenus-de-gallica).
