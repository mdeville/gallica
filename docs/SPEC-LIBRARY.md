# gallica — research library specification

Status: proposal, 2026-12-23. Nothing here is implemented. The crates named
are those of [blessed.rs](https://blessed.rs) where it has one. It extends
[SPEC.md](SPEC.md), which stays the reference for downloading.

## 1. Goal

Turn the downloader into a tool for studying what was downloaded: a local
library that can be searched by meaning and read comfortably.

The users are researchers who work on illustrated stories, bande dessinée
and manuscripts, mostly in periodicals. The question the design is measured
against:

> Find the female characters in illustrated stories set in the Middle Ages,
> in *Les Belles Images* and *La Semaine de Suzette*.

Gallica cannot answer it. Its search works on catalogue records and on OCR
made for columns of print, which misses hand-lettered captions and balloons
and knows nothing of what is drawn. The answer is in the images.

| Material, by importance | What matters in it |
|---|---|
| Periodicals | stories spread over pages and issues, mixed with other content |
| Illustrated stories | characters, actions, setting, the text under or in the images |
| Manuscripts | no usable OCR at all |
| Images | content only |

Visual style (layout, balloons or captions, colour, technique) is recorded
but comes second to content.

Not goals: replacing Gallica's viewer for documents that are not downloaded,
training models, or sharing a library between users.

## 2. Principles

1. **Local first.** The library is what is on disk. Reading and searching
   never wait for the BnF. Fetching more goes through the existing engine,
   within `Quotas::bnf()`.
2. **AI is optional.** Without an API key the library, the keyword search and
   the reader work. With one, pages can be analysed and searched by meaning.
   The key is the user's own.
3. **Pay once.** The result of a paid call is stored and never asked again
   for the same image, model and prompt.
4. **Every machine-made statement can be traced and corrected.** A record
   keeps the model and the prompt version that produced it. The researcher
   can correct it, and a correction is never overwritten by a new analysis.
5. **Citable.** Every result leads back to the ARK and the page on Gallica.
6. **In the core.** As in SPEC.md: front ends draw state and emit actions.
   The command line, the MCP server and the desktop application get the same
   library.

## 3. Units

| Unit | Is | Identified by |
|---|---|---|
| Document | an issue of a periodical, or a single document | its ARK |
| Page | one view of a document, one image file | ARK and view number |
| Story | pages that belong together, within or across issues | assigned, see 5.4 |

The page is the unit of analysis and of search. The story is a grouping
built on top of it, later.

## 4. The library index

One database file, `library.sqlite`, at the root of the output directory.
The store is chosen in 4.1.

- **Built from the existing layout.** A scan reads the folders of SPEC.md
  4.7 (`metadata.json`, `done.json`, the image files) and records documents
  and pages. The layout and `done.json` do not change, so resuming downloads
  works as before, and a library downloaded with an older version is picked
  up as it is.
- **Three kinds of content**, by what it costs to lose:

| Content | Source | If the file is lost |
|---|---|---|
| Inventory: documents, pages, paths, image size | the folders | rebuilt by a scan |
| Analysis: transcription, description, vectors | paid calls | paid again |
| Annotations: corrections, tags, saved searches | the researcher | gone |

  So the file is user data. `gallica library export` writes the analysis and
  the annotations as JSON lines, and `import` reads them back: this is the
  backup, and the way to move a library to another machine.

- **Tables** (sketch):

| Table | Holds |
|---|---|
| `documents` | ARK, title, date, periodical, path |
| `pages` | document, view, image path, variant, pixel size, content hash (`blake3`) |
| `analyses` | page, stage, model, prompt version, the record as JSON, cost |
| `texts` | page, full-text index of transcription and description |
| `vectors` | page, model, the embedding |
| `annotations` | page, corrected fields, tags, notes |
| `stories` | title, author, the ordered pages |

- **Vectors without a vector database.** At 100,000 pages and about 1,000
  dimensions, the vectors are some 400 MB as 32-bit floats, a quarter of that
  as 8-bit integers. Comparing a query with all of them takes tens of
  milliseconds. An index structure is not needed at this scale.

- **The scan** walks the folders with `walkdir`. The hash of each image is
  what ties an analysis to the exact file: a page downloaded again in
  another size is another image. Watching the folder while the application
  is open (`notify`) can come later. A scan on demand is enough to start.

### 4.1 The store

Proposed: [Turso](https://github.com/tursodatabase/turso), the SQLite
compatible database written in Rust (`turso` on crates.io).

| For | Against |
|---|---|
| Pure Rust: no C code in the Windows cross build and the zig build | Before 1.0 |
| Async, as the engine is | Its full-text search is experimental, built on tantivy, with its own syntax and not FTS5 |
| Vector functions in SQL (`vector32`, `vector_distance_cos`): the exact search of this spec is one query | Approximate vector indexes are only on its roadmap. Not needed at this scale |
| The file has the SQLite format | Whether a file with its full-text index still opens in SQLite is not known |

The store sits behind one module of the core, which is the only code that
knows which database it is. Three checks come before anything is built on
it:

1. It builds in the three release paths: the MinGW cross build, zig with
   glibc 2.28, and macOS.
2. Its full-text search is good enough on French: accents, elisions
   ("l'enfant"), plurals.
3. A library file can be read with the ordinary SQLite tools.

Fallback, if one fails: `rusqlite` with the bundled SQLite and FTS5, the
vectors stored as blobs and compared in the core (`bytemuck` to read them
as floats, `rayon` to compare in parallel). Nothing else in this spec
changes. A failure of the second check alone can also be answered by
keeping Turso and indexing the text with tantivy directly.

Because the store is young, the export of this section is not optional: it
is written from the first version that stores an analysis.

## 5. Page analysis

A background job of the engine, like a download: it has a plan with an
estimate, progress, pause and resume, and it stops on a refusal.

### 5.1 Stages

| Stage | Does | Cost |
|---|---|---|
| 0. Inventory | finds pages on disk | none |
| 1. Triage | decides whether the page is worth analysing: does it carry an illustrated story, a manuscript page, an image? | none or very small |
| 2. Reading | transcribes the text in reading order and describes the content, as one structured record | the main cost |
| 3. Embedding | turns the record into a vector | small |

Each stage only handles pages the previous one kept, and each result is
stored on its own, so a later stage can be redone without the earlier ones.

### 5.2 The page record

What stage 2 returns, as JSON that follows a schema (structured output):

| Field | Content |
|---|---|
| `kind` | illustrated story, comic strip, illustration, text, advertisement, cover, manuscript, other |
| `story` | title as printed, author and illustrator if named, episode marks ("à suivre", "suite", a number) |
| `transcription` | the text, in reading order, with captions and balloons told apart |
| `summary` | what happens on the page, in a few sentences |
| `setting` | the period depicted (not the date of publication), the place, with the visual evidence |
| `characters` | for each: name if given, gender, age group, role in the action, social position, what they do |
| `themes` | free keywords |
| `style` | layout (panels, single image), text in captions or in balloons, colour, technique |
| `confidence` | where the model was unsure |

The fields `kind`, `setting.period` and `characters.gender` use closed
lists, so they can be filtered exactly. The reference question becomes:
kind is a story, period depicted is medieval, at least one female character.
The semantic search then ranks inside that set.

The prompt and the schema carry a version. Changing them does not
invalidate existing records: pages are re-analysed only on request.

### 5.3 Models

Through [mistral-rs](https://crates.io/crates/mistral-rs), which has the
calls needed: `ocr().process`, `chat().complete` with images and a response
schema, `embeddings().create`, and the `batch()` jobs.

Which model reads a page best, and whether one multimodal call can replace
OCR followed by a description, is decided by the experiment of section 9.
The embeddings are made from text (the transcription and the description).
The model names are settings, not constants.

Analysis sits behind a trait in the core, with the Mistral implementation in
its own crate. Tests use a fake, or a mock server at `base_url`: they never
call the real API. Another provider, or a local model, is another
implementation.

### 5.4 Stories

Later, and built from the page records: consecutive pages and issues with
the same story title or matching episode marks are proposed as one story.
The researcher confirms, splits or merges. Nothing depends on it before.

## 6. Cost

The target is up to 100,000 pages. Cost is designed for, in this order:

1. **Choose what to analyse.** Analysis is asked for a periodical, a range
   of years, or a selection. Never for the whole library by default.
2. **Estimate first.** As `plan` does for downloads: the number of pages per
   stage, the expected cost from the prices in the settings, and the time.
   A budget setting stops the job when it is reached.
3. **Triage before reading.** A page of plain text or advertisements is not
   sent to stage 2. How to triage for free or nearly is an open question
   (section 12).
4. **Batch.** Jobs that can wait go through the batch API.
5. **Smallest image that works.** The default preview (about 1024×1536) is
   what is already on disk. A larger image is fetched only for pages whose
   record reports unreadable text, because the BnF allows about ten of those
   a minute.
6. **Sample.** `--sample N` analyses N pages spread over the selection, to
   see the quality and the real cost before the rest.

The store records the cost of each call, so the library can report what a
corpus has cost.

## 7. Search and corpus building

- **Hybrid.** A query runs as a keyword search on the full-text index and as
  a semantic search on the vectors, and the two rankings are merged. A name
  ("Bécassine") is a keyword matter. "A girl disguised as a page" is not.
- **Filters** on the closed fields, the periodical and the dates.
- **Without a key**, keyword search and filters still work on what was
  analysed before. The semantic part needs one call per query, to embed it.
- **A result** shows the page image, the story title, the summary, the
  matching passage, and why it matched.
- **A corpus is the product.** The researcher keeps results in a named
  collection, tags and corrects them, and exports the collection as CSV
  (`csv`) or JSON: one row per page with the ARK, the Gallica URL of the page, the date,
  the record and the annotations. A saved search can be run again after more
  pages are analysed.

## 8. Interfaces

### 8.1 Headless commands

| Command | Does |
|---|---|
| `gallica library scan` | updates the inventory from the folders |
| `gallica library plan <selection>` | what an analysis would process and cost |
| `gallica library analyse <selection>` | runs it (`--sample`, `--budget`, `--stage`) |
| `gallica library search <query>` | results as text or `--json` |
| `gallica library show <ark> <view>` | the record of a page |
| `gallica library export` / `import` | the backup of section 4, as JSON lines, compressed (`flate2`) |

Exit codes as in SPEC.md, with 3 also for a provider that refuses the key.

### 8.2 MCP

Two read-only tools, `library_search` and `library_page`, so that an
assistant can work on the researcher's corpus. Analysis is not offered as a
tool: it spends the user's money.

### 8.3 Desktop: the reader

| View | Shows |
|---|---|
| Library | periodicals and documents on disk, how much of each is analysed |
| Search | the query, the filters, the results as a grid of pages |
| Page | the image with zoom and pan, the record beside it, editable, and the next and previous page of the issue or of the story |
| Collections | the corpora, their export |
| Gallica | the search window of SPEC.md 5.3, with previews, to find and download more |

The terminal UI gets the library and search lists, not the reader.

### 8.4 Toolkit

Open. The reader is where egui is weakest (text, large images, long grids),
but egui is what the release pipeline is built around (OpenGL, the MinGW
cross build for Windows, glibc 2.28). The candidates, all listed on
blessed.rs:

| Toolkit | Why consider it |
|---|---|
| `egui` | what exists: no migration, known to build everywhere we ship |
| `gpui` | the text and layout quality of Zed, redraws only on change |
| `slint` | declarative, good text, a software renderer for weak machines |

It is decided by a spike: the Page view alone, in each, judged on the zoom
of a large image, text selection in the record, and whether the Windows and
Linux release builds still work. The core does not depend on the outcome.

## 9. First step: an experiment

Before any of the above is built, check that the search is worth building.

1. About 100 pages already on disk, from *Les Belles Images* and *La Semaine
   de Suzette*, of different years, chosen by someone who knows them.
2. A draft of the prompt and schema of 5.2, run on them. In an example or a
   scratch crate, outside the workspace's releases.
3. Twenty real queries, the reference question first.

It answers: is the record right often enough, which model and image size are
needed, does one call suffice, is the page the right unit, and what a page
costs. Sections 5 and 6 are revised with the results.

## 10. Implementation order

1. The experiment of section 9.
2. The three checks of 4.1, then the index and `library scan`, without any
   AI.
3. Analysis behind its trait, the Mistral crate, `library plan` and
   `analyse`.
4. Search: full text, vectors, filters, `library search`, the MCP tools.
5. Collections, annotations, export and import.
6. The toolkit spike, then the reader.
7. Stories.

Each step is usable on its own from the command line.

## 11. Testing

As in SPEC.md: no test touches the network. The index is tested on the
existing fixtures laid out in a temporary directory. Analysis is tested with
a fake that returns recorded records, and the Mistral crate against a mock
server. Search quality is not a unit test: the pages and queries of the
experiment are kept as an evaluation set, run by hand when the prompt or a
model changes.

## 12. Open questions

1. **Triage.** Gallica's ALTO marks illustrations, but the quota is 6 files
   a minute: twelve days for 100,000 pages. Alternatives: a measure made
   locally on the image, or a cheap model on a small thumbnail. To be tried
   in the experiment.
2. **Rights.** Analysis sends page images to a third party. Most of the
   material is in the public domain, but some periodicals run late enough
   that it is not certain, and the BnF's conditions of use apply. What the
   tool should say or check before sending is to be decided.
3. **The page as unit.** A page with a strip and an unrelated text gives a
   mixed record. If the experiment shows it hurts, the record becomes a list
   of items per page.
4. **The store.** Turso or the fallback: the checks of 4.1 decide. If the
   fallback is taken, the bundled SQLite is C code in the Windows cross
   build and the zig build, which is expected to work and to be checked.
5. **Languages.** The material is French. Should the records be written in
   French, so that keyword search matches the researcher's words, or in
   English? Proposal: French, with the closed lists language-neutral.
6. **Several machines.** Export and import cover a move. Two people working
   on one corpus are out of scope for now.
7. **Changing the embedding model** means embedding everything again. Cheap,
   but the vectors of two models cannot be mixed: the store keeps the model
   with each vector and the search uses one.
