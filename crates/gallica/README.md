# gallica

[![crates.io](https://img.shields.io/crates/v/gallica.svg)](https://crates.io/crates/gallica)
[![docs.rs](https://img.shields.io/docsrs/gallica)](https://docs.rs/gallica)
[![Release](https://img.shields.io/github/v/release/mdeville/gallica)](https://github.com/mdeville/gallica/releases/latest)
[![CI](https://github.com/mdeville/gallica/actions/workflows/release.yml/badge.svg)](https://github.com/mdeville/gallica/actions/workflows/release.yml)
[![MSRV](https://img.shields.io/crates/msrv/gallica)](https://github.com/mdeville/gallica/blob/main/crates/gallica/Cargo.toml)
[![License: MIT](https://img.shields.io/crates/l/gallica)](https://github.com/mdeville/gallica/blob/main/LICENSE)

A client for the APIs of [Gallica](https://gallica.bnf.fr), the digital library
of the Bibliothèque nationale de France.

This crate is the SDK of the
[gallica bulk downloader](https://github.com/mdeville/gallica), whose command
line, terminal UI and desktop GUI are released there as binaries.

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

## Being a good citizen

Gallica is a public service. Keep the default throttling, identify your
client with a `User-Agent` that includes a way to contact you, and read the
[conditions of use](https://gallica.bnf.fr/html/und/conditions-dutilisation-des-contenus-de-gallica).

## License

[MIT](https://github.com/mdeville/gallica/blob/main/LICENSE).
