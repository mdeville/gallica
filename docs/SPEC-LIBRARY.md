# gallica — research library specification

Status: 2026-12-23. What needs no AI is implemented in the core, the command
line, the MCP server and the desktop application: the index and its scan (4), keyword search on the
text of Gallica, tags, notes, collections and backup (7, 8). The rest
is a proposal; section 10 says which is which. The crates named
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

Visual style (layout, balloons or captions, colour, technique) comes second
to content.

Not goals: replacing Gallica's viewer for documents that are not downloaded,
training models, or sharing a library between users.

## 2. Principles

1. **Local first.** The library is what is on disk. Reading and searching
   never wait for the BnF. Fetching more goes through the existing engine,
   within `Quotas::bnf()`.
2. **AI is optional.** Without an API key the library, the keyword search and
   the reader work. With one, pages can be analysed and searched by meaning.
   The key is the user's own (5.5).
3. **Pay once.** The result of a paid call is stored and never asked again
   for the same image, model and prompt.
4. **Every machine-made statement can be traced and corrected.** A record
   keeps the model and the prompt version that produced it. The researcher
   can correct it, and a correction is never overwritten by a new analysis.
5. **The questions are the researcher's.** What is asked of each page is
   written by the user and changes as the research does (5.3). The tool
   fixes only what search and reading need.
6. **Citable.** Every result leads back to the ARK and the page on Gallica.
7. **In the core.** As in SPEC.md: front ends draw state and emit actions.
   The command line, the MCP server and the desktop application get the same
   library.

## 3. Units

| Unit | Is | Identified by |
|---|---|---|
| Document | an issue of a periodical, or a single document | its ARK |
| Page | one view of a document, one image file | ARK and view number |
| Story | pages that belong together, within or across issues | assigned, see 5.6 |

The page is the unit of analysis and of search: one record per page, also
when a page mixes a strip with unrelated text. The story is a grouping built
on top of it, later.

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
| Analysis: readings, answers, vectors | paid calls | paid again |
| Annotations: corrections, tags, saved searches | the researcher | gone |

  So the file is user data. `gallica library export` writes the analysis and
  the annotations as JSON lines, and `import` reads them back: this is the
  backup, and the way to move a library to another machine.

- **Tables** (sketch):

| Table | Holds |
|---|---|
| `documents` | ARK, title, date, periodical, path, variant |
| `pages` | document, view, image file, pixel size, content hash (`blake3`) |
| `texts` | full-text index: the text of Gallica (`text.txt`), by page |
| `tags`, `notes` | page, what the researcher wrote |
| `collections`, `collection_pages` | the named corpora |

  To come with the analysis:

| Table | Holds |
|---|---|
| `readings` | page, model, prompt version, the core record as JSON, cost |
| `answers` | page, grid, question and its version, the value, who gave it (model or researcher), cost |
| `vectors` | page, model, the embedding |
| `corrections` | page, corrections of the core record |
| `stories` | title, author, the ordered pages |

- **Annotations name a page by its ARK and view**, not by a row of the
  inventory. A folder can leave the disk and come back: the scan rebuilds the
  inventory and never touches what the researcher added.

- **The text of Gallica** is worth indexing before any analysis, where it was
  saved (`save_text`). A form feed separates the views. When there are not as
  many parts as views, a page is missing and those after it are shifted: the
  text is then indexed for the document as a whole, and a result says so
  instead of giving a page that may be wrong. That is 1 text in 27 of the
  first library tried.

- **Vectors without a vector database.** At 100,000 pages and about 1,000
  dimensions, the vectors are some 400 MB as 32-bit floats, a quarter of that
  as 8-bit integers. Comparing a query with all of them takes tens of
  milliseconds. An index structure is not needed at this scale.

- **The scan** walks the folders with `walkdir`. The hash of each image is
  what ties an analysis to the exact file: a page downloaded again in
  another size is another image. Watching the folder while the application
  is open (`notify`) can come later. A scan on demand is enough to start.

### 4.1 The store

**Decided: `rusqlite` with the bundled SQLite and FTS5**, the fallback below.
Turso was tried on 2026-12-23 and failed the second and third checks:

| Check | Turso | `rusqlite` |
|---|---|---|
| Builds in the release paths | 0.8.4, the stable version, does not compile with its full-text feature on Rust 1.100. 0.9.0-pre.10 does, natively | yes: MinGW, zig with glibc 2.28, and nix on Linux. nixpkgs has to be told not to use its own SQLite (`nix/`). macOS is not checked yet |
| Search on French | elisions are cut, but `becassine` does not find "Bécassine" nor `enfants` "enfant" | accents are folded by the index; elisions, plurals and ligatures are handled on the words of the query |
| Read by ordinary SQLite tools | without a full-text index only: with one, `sqlite3` reports a malformed schema | yes |

What follows is the proposal as it was made. The store is one module,
`library/store.rs`: Turso can be tried again when it has matured.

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
| 1. Triage | decides whether the page is worth analysing: does it carry an illustrated story, a manuscript page, an image? | none or small |
| 2. Reading | transcribes the text and describes the content: the core record | the main cost |
| 3. Answers | answers the questions of a grid, from the image during the reading or from the stored record later | none to small |
| 4. Embedding | turns the record into a vector | small |

Each stage only handles pages the previous one kept, and each result is
stored on its own, so a stage can be redone without the others.

### 5.2 The core record

What every reading returns, whatever the research. Search, the reader and
stories depend on it, so the tool defines it:

| Field | Content |
|---|---|
| `kind` | illustrated story, comic strip, illustration, text, advertisement, cover, manuscript, other |
| `story` | title as printed, author and illustrator if named, episode marks ("à suivre", "suite", a number) |
| `transcription` | the text, in reading order, with captions and balloons told apart |
| `description` | what is shown and what happens, in neutral terms and in detail: who, doing what, where, dressed how, in what kind of image |
| `confidence` | where the model was unsure, unreadable text |

The record is written in French, the language of the material and of the
researcher's queries. The values of `kind` are identifiers.

The description is deliberately richer than a summary: it is what later
questions are answered from without paying for the image again.

### 5.3 Grids: the researcher's questions

Everything analytical is asked by the user, in a **grid**: a TOML file in
`grids/` of the library, with one entry per question.

```toml
# grids/personnages-feminins.toml
title = "Personnages féminins dans les récits médiévaux"

[[question]]
id = "epoque"
ask = "À quelle époque se déroule l'action représentée ? (pas la date de publication)"
answer = { one_of = ["antiquite", "moyen-age", "epoque-moderne", "contemporain", "indetermine"] }

[[question]]
id = "personnages"
ask = "Liste des personnages qui agissent sur cette page."
answer = { list_of = { nom = "text", genre = { one_of = ["femme", "homme", "indetermine"] }, role = "text" } }

[[question]]
id = "heroine"
ask = "Le personnage principal est-il une femme ou une fille ?"
answer = "yes_no"
```

- **Forms of answer:** one value of a list, yes or no, free text, a number,
  or a list of entries made of those. A closed answer becomes a search
  filter without more work. The reference question of section 1 is then:
  `epoque` is `moyen-age`, and one of `personnages` has `genre` `femme`.
- **Several grids** live in one library and apply to the same pages: one
  per line of research. A grid is applied to a selection of pages, not
  necessarily to all.
- **A grid grows.** Each question has its own version, taken from its text
  and its form. Adding a question, or changing one, asks only that question
  again, only where the grid was applied. The answers of an older version
  are kept and marked as such, never mixed with the new ones.
- **Where the answer comes from.** A question asked when the page is read
  is answered from the image, in the same call. A question added later is
  first answered from the stored transcription and description, by a text
  call that costs a fraction of a reading. The user can ask for the image
  to be looked at again, for the questions the description cannot answer.
- **Written with help.** A grid is expected to be drafted by an assistant
  with the researcher. `gallica library grid check` validates a file and
  shows the schema sent to the model and what applying it would cost.
- **Corrections.** The researcher can overrule any answer. A corrected
  answer is kept through re-analysis.

### 5.4 Models

Through [mistral-rs](https://crates.io/crates/mistral-rs). Two ways to read
a page exist in the API, and the experiment of section 9 chooses:

| Way | Call | Note |
|---|---|---|
| OCR with annotations | `ocr().process` with `document_annotation_format` and `document_annotation_prompt`, and `bbox_annotation_format` for each image found on the page | transcription and structured record in one call; the annotation of each image region may suit pages that mix content |
| Multimodal chat | `chat().complete` with the image and a response schema | more freedom in the prompt |

Model names are settings, not constants.

**Embeddings.** The vector of a page is made from its core record alone
(transcription and description), with Mistral Embed through
`embeddings().create`. It is computed once and does not change when a grid
does: the answers of a grid act through the filters, which are exact.

- *Why the service and not a local model:* the cost is negligible (section
  6), and a local model means an inference runtime in native code in the
  Windows cross build and the zig build, a download of several hundred MB
  and hours of CPU for a large library. What it would bring is semantic
  search without network or key. Deferred: the trait allows it, and the
  store keeps the model with each vector.
- *A candidate second vector:* Mistral Multimodal Embed ("Clipstral") puts
  images and multilingual text in one space of 1,024 dimensions, with open
  weights. A query could then be compared with the page image itself, which
  suits what is depicted and visual style more than narrative. Its price
  and its use through mistral-rs are not known yet. The experiment tries it
  beside the text vector, not in its place.

**Batch by default.** An analysis job goes through `batch()`: it is cheaper
and nothing waits for it. Direct calls are for what the user waits for: the
page open in the reader, and the embedding of a search query.

Analysis sits behind a trait in the core, with the Mistral implementation
in its own crate. Tests use a fake, or a mock server at `base_url`: they
never call the real API. Another provider, or a local model, would be
another implementation. None is planned.

### 5.5 What may be sent, and with which key

- **Rights.** Only pages of a document whose record declares the public
  domain (`dc:rights`, already read by the SDK) are sent to a provider. The
  plan lists the documents left out, and the user can allow one of them
  explicitly. If this stops too much of real corpora, it becomes a warning
  acknowledged once.
- **The key** is read from `MISTRAL_API_KEY` if set. Otherwise, if the
  settings say so, from the keychain of the system (the `keyring` crate),
  where `gallica library key set` stores it. It is never written to the
  settings file, to `job.json` or to a log. A server without a keychain uses
  the variable.

### 5.6 Stories

Later, and built from the core records: consecutive pages and issues with
the same story title or matching episode marks are proposed as one story.
The researcher confirms, splits or merges. Nothing depends on it before.

## 6. Cost

The target is up to 100,000 pages, starting small. Cost is designed for, in
this order:

1. **Choose what to analyse.** Analysis is asked for a periodical, a range
   of years, or a selection. Never for the whole library by default.
2. **Estimate first.** As `plan` does for downloads: the number of pages per
   stage, the expected cost from the prices in the settings, and the time.
3. **A budget** in the settings stops any job when it is reached.
4. **Batch**, as said in 5.4.
5. **Triage before reading.** A page of plain text or advertisements is not
   read. Triage may itself cost a small call per page, when that is clearly
   less than the readings it avoids: the plan shows both figures (6.1).
6. **Read once, ask often.** The reading is the expensive call and happens
   once per page. Questions added later are answered from its text.
7. **Smallest image that works.** The default preview (about 1024×1536) is
   what is already on disk. A larger image is fetched only for pages whose
   record reports unreadable text, because the BnF allows about ten of those
   a minute.
8. **Sample.** `--sample N` analyses N pages spread over the selection, to
   see the quality and the real cost before the rest.

The store records the cost of each call, so the library can report what a
corpus, a grid or a question has cost.

### 6.1 Orders of magnitude

With the prices of Mistral's documentation on 2026-12-23, in US dollars,
without the batch discount (50%, not confirmed for OCR). The token counts
are assumptions that the experiment replaces with measures.

| Call | Assumption | Per 1,000 pages |
|---|---|---|
| Triage | smallest vision model (Ministral 3 3B, $0.10 per million tokens), image reduced to about 512×768, one word answered | $0.06 |
| Reading, OCR 4.1 with annotations | $5 per 1,000 annotated pages | $5 |
| Reading, vision chat | Ministral 3 14B ($0.20 per million tokens), a 1024×1536 image (about 2,000 tokens), 2,500 tokens in and 1,500 out | $0.80 |
| One question from text | 1,600 tokens in, 100 out, Ministral 3 3B to Mistral Small 4 | $0.17 to $0.30 |
| Embedding | Mistral Embed ($0.10 per million tokens), 1,500 tokens | $0.15 |

For 100,000 pages read with annotated OCR:

| Pages with stories | No triage | With triage |
|---|---|---|
| 30% | $500 | $156 |
| 60% | $500 | $306 |
| 90% | $500 | $456 |

Triage costs about an eightieth of a reading, so it pays as soon as it sets
aside more than one page in a hundred. The question about triage is
therefore not its price but its mistakes: a story page set aside is never
read. The plan and the library show the pages triage set aside, so that
they can be checked by eye.

## 7. Search and corpus building

- **Hybrid.** A query runs as a keyword search on the full-text index and as
  a semantic search on the vectors, and the two rankings are merged. A name
  ("Bécassine") is a keyword matter. "A girl disguised as a page" is not.
- **Filters** on `kind`, on the closed answers of any grid, on the
  periodical and on the dates.
- **Without a key**, keyword search and filters still work on what was
  analysed before. The semantic part needs one call per query, to embed it.
- **A result** shows the page image, the story title, the description, the
  matching passage, and why it matched.
- **Before any analysis**, the keyword search runs on the text of Gallica, by
  page, with the filters that exist: periodical, years, tag, collection.
- **A corpus is the product.** The researcher keeps results in a named
  collection, tags and corrects them, and exports the collection as CSV
  (`csv`) or JSON: one row per page with the ARK, the Gallica URL of the
  page, the date, the record, the answers of the chosen grids and the
  annotations. A saved search can be run again after more pages are
  analysed. Saved searches wait for the analysis, whose filters they hold.

## 8. Interfaces

### 8.1 Headless commands

Implemented (`--json` prints any answer as JSON):

| Command | Does |
|---|---|
| `gallica library scan` | updates the inventory from the folders |
| `gallica library list [<ark>]` | the periodicals and documents, or the issues of a periodical |
| `gallica library search <words>` | pages by their text, `--in`, `--years`, `--tag`, `--collection` |
| `gallica library show <ark> <view>` | all that is known of a page |
| `gallica library tag` / `note` | annotates pages |
| `gallica library collection list` / `add` / `remove` / `delete` / `export` | the corpora, exported as CSV or JSON |
| `gallica library export` / `import` | the backup of section 4, as JSON lines, compressed (`flate2`) if the file name ends in `.gz` |

To come:

| Command | Does |
|---|---|
| `gallica library plan <selection>` | what an analysis would process and cost |
| `gallica library analyse <selection>` | reads the pages, and applies `--grid` if given (`--sample`, `--budget`, `--stage`) |
| `gallica library grid list` / `check` / `apply` | the grids of 5.3 |
| `gallica library key set` / `clear` | the key in the keychain |

Exit codes as in SPEC.md, with 3 also for a provider that refuses the key.

### 8.2 MCP

| Tool | Does | Spends |
|---|---|---|
| `library_search` | searches the library | at most the embedding of the query |
| `library_page` | the record and the answers of a page | nothing |
| `library_plan` | what an analysis would cost | nothing |
| `library_analyse` | reads pages or applies a grid | within the MCP budget |

`library_search` and `library_page` are implemented, without the semantic
part and the records: they spend nothing.

The MCP budget is a setting of its own, separate from the budget of the
user's own jobs: an amount per request and an amount per day. An assistant
cannot read or change it. A request above it is refused with the estimate,
so that the assistant can ask the user or narrow the selection. The rule of
5.5 on rights applies, and no tool allows a document left out.

An assistant can also write a grid file, which is how grids are expected to
be drafted. Applying it is `library_analyse`.

### 8.3 Desktop: the reader

The first four views below are implemented (`gallica-gui/src/library`), without
the theme and what depends on the analysis: the records, the grids and the
stories.

Built in egui, as the rest of the application: one toolkit, and the release
builds stay as they are. The default look of egui is not kept. The reader
comes with a theme of its own (colours, type, spacing), applied to the whole
application.

| View | Shows |
|---|---|
| Library | periodicals and documents on disk, how much of each is read, the grids and where they are applied |
| Search | the query, the filters, the results as a grid of pages |
| Page | the image with zoom and pan, the record and the answers beside it, editable, and the next and previous page of the issue or of the story |
| Collections | the corpora, their export |
| Gallica | the search window of SPEC.md 5.3, with previews, to find and download more |

The terminal UI gets the library and search lists, not the reader.

## 9. First step: an experiment

To do. It waits for the pages, and is to be run on a machine with a
display, where the results can be looked at next to the images.

Before any of the above is built, check that the search is worth building.

1. **Pages:** about 100, from issues of *Les Belles Images* and *La Semaine
   de Suzette* that the researcher names by ARK. Among them, pages known to
   hold stories set in the Middle Ages with female characters, stories that
   are not, and pages with no story: what is found, missed and wrongly
   returned can then be counted.
2. **Queries:** about twenty that the researcher would really type, the
   reference question first.
3. **Code:** a small program in `experiments/` of this repository, outside
   the workspace and the releases. It reads the downloaded pages, runs a
   draft of the core record and of one grid, and writes the results beside
   the images.
4. **Budget:** a ceiling of 10 euros of API calls, at which it stops.

It answers:

- Is the core record right often enough, and the description rich enough to
  answer a question added afterwards?
- OCR with annotations or multimodal chat (5.4)? Which model, which image
  size?
- Is one record per page enough for pages that mix content?
- What does a page cost, read directly and in batch, and what does a
  question cost when answered from text?
- Can triage be done for free? If it is a model call, how many story pages
  does it wrongly set aside?
- Does a second vector made from the image (Mistral Multimodal Embed) find
  pages that the text vector misses?

Sections 5 and 6 are revised with the results.

## 10. Implementation order

1. The experiment of section 9.
2. *Done.* The three checks of 4.1, then the index and `library scan`,
   without any AI.
3. Analysis behind its trait, the Mistral crate, the key, the rule on
   rights, `library plan` and `analyse`: the core record only.
4. Grids: the file format, `grid check` and `apply`, answers from the image
   and from text.
5. Search: vectors, filters on the records and the answers, the MCP budget.
   *Done:* full text, `library search`, the MCP tools that read.
6. *Done,* corrections and saved searches aside. Collections, annotations,
   export and import.
7. The reader and the theme. *Done:* the library, search, page and collections
   views, with the default look.
8. Stories.

Each step is usable on its own from the command line. Export and import of
what is stored come with step 3, as 4.1 requires.

## 11. Testing

As in SPEC.md: no test touches the network. The index is tested on the
existing fixtures laid out in a temporary directory. Analysis is tested with
a fake that returns recorded records, and the Mistral crate against a mock
server. Grid files are tested as data: parsing, the schema generated, the
versions. Search quality is not a unit test: the pages and queries of the
experiment are kept as an evaluation set, run by hand when a prompt or a
model changes.

## 12. Open questions

1. **Triage.** Gallica's ALTO marks illustrations, but the quota is 6 files
   a minute: twelve days for 100,000 pages. Alternatives: a measure made
   locally on the image, or a cheap model on a small thumbnail. To be tried
   in the experiment.
2. **Answers from text.** How often can a new question be answered from the
   stored description, and how does the tool know when it cannot? To be
   measured in the experiment.
3. **The store.** Decided: the fallback, see 4.1. The macOS build is still to
   be checked, by the CI.
4. **Free-text answers in search.** The vector is made from the core record
   alone (5.4), so a free-text answer of a grid is found by keyword only.
   If the experiment shows searches missing what such answers hold, the
   answers of chosen grids are added to the vector.
5. **Several machines.** Export and import cover a move. Two people working
   on one corpus are out of scope for now.
6. **Changing the embedding model** means embedding everything again. Cheap,
   but the vectors of two models cannot be mixed: the store keeps the model
   with each vector and the search uses one.
