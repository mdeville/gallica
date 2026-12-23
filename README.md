# gallica

[![crates.io](https://img.shields.io/crates/v/gallica.svg)](https://crates.io/crates/gallica)
[![docs.rs](https://img.shields.io/docsrs/gallica)](https://docs.rs/gallica)
[![Release](https://img.shields.io/github/v/release/mdeville/gallica)](https://github.com/mdeville/gallica/releases/latest)
[![CI](https://github.com/mdeville/gallica/actions/workflows/release.yml/badge.svg)](https://github.com/mdeville/gallica/actions/workflows/release.yml)
[![MSRV](https://img.shields.io/crates/msrv/gallica)](https://github.com/mdeville/gallica/blob/main/crates/gallica/Cargo.toml)
[![License: MIT](https://img.shields.io/crates/l/gallica)](https://github.com/mdeville/gallica/blob/main/LICENSE)

A bulk downloader for [Gallica](https://gallica.bnf.fr), the digital library of
the Bibliothèque nationale de France, written in Rust.

![The library of the desktop application: the issues of a periodical, a page to zoom, a search in the text and a collection](docs/demo.gif)

<sub>*La Semaine de Suzette*, 1914. Source: gallica.bnf.fr / BnF.</sub>

The project is built in layers:

1. **`crates/gallica`** — a client SDK for the Gallica APIs;
2. **`crates/gallica-core`** — the application core shared by the front ends;
3. **`crates/gallica-tui`** and **`crates/gallica-gui`** — the command line and
   terminal UI, and the cross-platform desktop GUI.

## The applications

| Binary | Crate | What it is |
|---|---|---|
| `gallica` | `crates/gallica-tui` | headless commands (`info`, `plan`, `download`, `library`...), the MCP server (`mcp`) and the terminal UI (`tui`, also the default) |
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

The desktop application is dark or light as the system is, or as chosen in its
Theme menu (`theme = "light"` in the settings).

### The library

The GUI has it under "Library", at the top left: browse and read the pages,
search their text, tag and annotate them, gather them in collections. On the
command line:

`gallica library` works on what was downloaded to the output folder. It never
contacts Gallica.

```sh
# Index the folders; again after a download, only what changed is read
gallica library scan
gallica library list
gallica library list cb32896464p

# Search the text of the pages (downloaded with --save-text)
gallica library search chevalier --in "semaine de suzette" --years 1914
gallica library search "petites filles" 'chât*'
gallica library show bpt6k997155v 4

# Annotate pages, gather them in a collection and export it
gallica library tag bpt6k997155v 3-4 "Moyen Âge"
gallica library note bpt6k997155v 4 "la suite au numéro 16"
gallica library collection add "Récits médiévaux" bpt6k997155v 3-4
gallica library collection export "Récits médiévaux" corpus.csv
```

Searches ignore accents and find plurals (`chevaux` finds "cheval"). `--json`
prints any answer for another program. The index is `library.sqlite` in the
output folder, an ordinary SQLite file. A scan can rebuild it, except the tags,
the notes and the collections: `gallica library export backup.jsonl.gz` saves
those, and `import` reads them back, on another machine too.

### For AI assistants

`gallica mcp` is a [Model Context Protocol](https://modelcontextprotocol.io)
server. Its tools are `search` (the catalogue: words, title, author, kind of
document, years, or a CQL query), `search_text` (the text of one document),
`library_search` and `library_page` (the library above, read only) and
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

## Being a good citizen

Gallica is a public service. Keep the default throttling, identify your
client with a `User-Agent` that includes a way to contact you, and read the
[conditions of use](https://gallica.bnf.fr/html/und/conditions-dutilisation-des-contenus-de-gallica).

## Contributing

[`CONTRIBUTING.md`](CONTRIBUTING.md) covers building, the checks and how
releases are made. The changes of each version are in
[`CHANGELOG.md`](CHANGELOG.md).

## License

[MIT](LICENSE).
