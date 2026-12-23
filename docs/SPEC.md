# gallica — application specification

Status: implemented 2026-10-26 (core, headless commands, TUI, GUI); kept as the design reference. Covers the terminal UI (ratatui), the
desktop GUI (egui/eframe) and the shared application core they are built on.
The SDK (`crates/gallica`) is specified by its own API documentation.

## 1. Goal

Give researchers a tool that downloads Gallica collections automatically and
politely: paste a Gallica URL or ARK, see what it is and what a download would
cost, choose a time range and an image size, start, watch progress, stop and
resume later. The same workflow is offered in three ways:

| Mode | Binary | For |
|---|---|---|
| Headless commands | `gallica info|plan|download` | scripts, servers, our own tests |
| Terminal UI | `gallica tui` (default when run with no subcommand in a terminal) | SSH sessions, keyboard users |
| Desktop GUI | `gallica-gui` | everyone else |

## 2. Framework choice

- **Terminal:** `ratatui` + `crossterm` (both on blessed.rs).
- **Desktop:** `egui` through `eframe` (blessed.rs, "immediate-mode UI with lots
  of widgets"). It is chosen over `iced` because it shares ratatui's
  immediate-mode model: a panel is a function that receives the current state,
  draws it and returns the user's actions, called once per frame. The two
  front ends therefore have the same shape, panel for panel, and the
  non-drawing code is shared outright. `eframe` runs on Linux, macOS and
  Windows (and the web, which we do not target) through `winit`.
  `egui_extras` provides the queue table; page previews are decoded in the
  background with `image`.
- **Headless:** `clap` for arguments, `indicatif` for progress bars.
- **Shared:** `tokio` runtime, `config` to load
  settings (file and environment) and `toml` to save them, `serde_json` for
  job files, `directories` for platform config paths, `tracing` for every
  log line (see 4.8), `tokio-util` for cancellation tokens.

What is shared is not widgets, which cannot be, but everything that decides
what a widget shows: the state, the actions, the engine, the formatting.

## 3. Crate layout

```
crates/
  gallica/        SDK
  gallica-core/   application core, UI-agnostic, fully testable with a mock server
  gallica-mcp/    the MCP server, a library: its tools drive the core
  gallica-tui/    binary `gallica`: clap subcommands + ratatui front end
  gallica-gui/    binary `gallica-gui`: eframe front end
```

`gallica-core` depends on `gallica` only. The front ends and `gallica-mcp`
depend on `gallica-core` and never call the SDK directly; both binaries start
the server of `gallica-mcp`.

## 4. Application core (`gallica-core`)

The core follows the Elm shape that both ratatui and egui apps naturally take:

```
            Action (user intent)                 Event (engine report)
Front end ───────────────────▶ App ◀────────────────────────── Engine
          ◀─────────────────── │ ───────────────────────────▶
            &AppState to draw  │  Command (SDK work to perform)
```

- `AppState`: everything a front end needs to draw. Plain data, `Clone`,
  no SDK types that cannot be displayed.
- `Action`: what the user can do. One enum, identical for all front ends.
- `Event`: what the engine reports back, through an unbounded `mpsc` channel.
- `App::update(&mut self, Action | Event) -> Vec<Command>`: pure state
  transition, unit tested without any I/O.
- `Engine`: owns the `gallica::Client` and the tokio runtime handle, executes
  `Command`s as tasks, emits `Event`s. Supports pause (a `watch` gate checked
  between views) and cancel (a `CancellationToken`, which drops the requests in
  flight or waiting for a quota).

### 4.1 State

```rust
pub struct AppState {
    pub target: Target,            // input text, resolution status, resolved resource
    pub settings: Settings,        // see 4.3
    pub plan: Option<Plan>,        // what a run would download, with estimates
    pub run: Run,                  // phase, per-item status, progress counters
}

pub enum Resolved {
    Periodical { ark, title, years: Vec<u16>, total_issues: Option<u32> },
    Document   { ark, title, date, typedoc, views: u32, rights: Vec<String> },
}

pub struct Plan {
    pub items: Vec<PlanItem>,      // one per issue (periodical) or one (document)
    pub views: u64,                // total views, when known; else an estimate
    pub estimate: Estimate,        // requests per quota class, minimum duration, bytes guess
}

pub struct PlanItem { pub id: ItemId, pub ark: Ark, pub date: Option<Date>, pub label: String, pub views: Option<u32> }

pub enum Phase { Idle, Resolving, Planning, Ready, Running, Paused, Finished, Failed(String) }

pub struct ItemState { pub status: ItemStatus, pub done_views: u32, pub total_views: Option<u32>, pub bytes: u64, pub error: Option<String> }
pub enum ItemStatus { Pending, Fetching, Done, Skipped, Failed }

pub struct Progress { pub items_done, items_total, views_done, views_total, bytes, started_at, rate_bps, quota_waits, eta }
```

### 4.2 Actions and events

```rust
pub enum Action {
    SetInput(String), Resolve,
    SetYears(Option<RangeInclusive<u16>>), SetMaxIssues(Option<usize>),
    SetVariant(ImageVariant), SetOutputDir(PathBuf), SetOverwrite(bool), SetSaveText(bool),
    BuildPlan, Start, Pause, Resume, Cancel, RetryFailed,
    OpenJob(PathBuf), Search(SearchRequest), SearchText(TextSearchRequest), Quit,
}

pub enum Event {
    Resolved { request: RequestId, result: Result<Resolved, Failure> },
    Planned { request: RequestId, result: Result<Plan, Failure> },
    ItemStarted(ItemId), ViewDone { item: ItemId, view: u32, bytes: u64, skipped: bool },
    ItemFinished(ItemId, Result<(), String>),
    QuotaWait { class: QuotaClass, for_: Duration },
    Log(LogLevel, String),
    Blocked(String), RunFailed(String),
    RunFinished { failed: u32, cancelled: bool },
    Searched { request: RequestId, result: Result<SearchPage, Failure> },
    TextSearched { request: RequestId, result: Result<TextMatches, Failure> },
}
```

Resolving, planning and opening a job carry a number. Only the answer to the
latest one counts: `App` ignores the others, and the engine stops working on
them.

Searching (`search.rs`) goes on beside the rest: it is allowed during a run,
and neither kind of search touches the target or the plan. Each kind has its
own numbering and its own task in the engine, so that a search does not make a
resolution out of date, and the answers land in `AppState::search` as a
`Lookup` (idle, running, done, failed).

- `Action::Search` asks the catalogue (SRU) for one page of results. A
  `SearchRequest` holds words, title, author, kind of document and years, all
  of which must hold, or a CQL query sent as it is; `SearchRequest::cql` builds
  the query, and a request with nothing to search is refused without a
  request. `SearchPage::next` is the position to ask for the following page.
- `Action::SearchText` searches the text of one document (`ContentSearch`):
  the pages that match with an excerpt or, given a view, the place of the
  words on its image. A periodical is refused: its text is searched issue by
  issue.

Every front end searches the catalogue: the `search` command, the search
windows of the two interfaces (5.3) and the MCP server. The text of a document
is searched from the `search-text` command and the MCP server. `SearchForm` is
what the windows let the user type, and `Searches::next_page` and
`previous_page` turn the pages.

### 4.3 Settings

Persisted as TOML in the platform config directory
(`directories::ProjectDirs::from("", "", "gallica")`, e.g.
`~/.config/gallica/config.toml`). Loading goes through the `config` crate,
layering, last wins: the defaults, the file (optional), then `GALLICA_*`
environment variables (`GALLICA_CONTACT`, `GALLICA_OUTPUT_DIR`, and `__` for
nested keys: `GALLICA_QUOTAS__DOCUMENT_TEXTS_PER_MINUTE`). The UI and CLI flags then
override per run. `App` keeps the settings of the file apart from those in
force: saving writes the file's plus the changes made in the UI, never the
values of the environment, of the flags or of an opened job. The years are
not saved and not read from the file: they belong to one target, and its job
file keeps them.

```toml
language = "fr"                      # of the messages; the one of the system when absent
theme = "dark"                       # of the desktop application: light | dark; as the system when absent
contact = "you@example.org"          # appended to the User-Agent; required before a run
output_dir = "~/Gallica"
variant = "highres"                   # highres | medres | width:<px> | full
overwrite = false
save_text = false                     # also fetch texteBrut per issue (6/min quota)
[quotas]                              # optional overrides if the BnF grants more;
requests_per_minute = 150             # a limit left out keeps the BnF's figure,
pdfs_per_minute = "unlimited"         # and this lifts one
iiif_images_per_minute = 100
iiif_bytes_per_minute = 15000000
```

### 4.4 Languages

Messages are written in English in the code, inside `t!` of `rust-i18n`, and
`locales/<code>.yml` in each of `gallica-core`, `gallica-tui` and
`gallica-gui` gives them in the other languages, one `"message": "translation"`
per line, by their English text. A message without translation shows in
English, so English has no file. `gallica_core::lang` lists the languages
(English, Chinese, Hindi, Spanish, French, Portuguese, Russian, Indonesian,
German: the most spoken ones that both interfaces can draw, which leaves out
Arabic and Urdu, since egui does not lay text out from right to left), finds
the one of the system, and sets the one of the process: `language` of the
settings, else the system's. `Action::SetLanguage` stores the setting; the
front end then calls `lang::apply`, since the language is global to the
process and `App::update` changes nothing outside the state.

Not translated: the `--help` of clap, the diagnostics of `tracing`, the
errors of the SDK, and the descriptions and field names of the MCP tools.
Words read back by the programs stay as they are: the variants (`highres`),
the kinds of `--kind`, the keys.

A test in each crate (`lang::check_translations`) reads the messages out of
the sources and fails when a file misses one, keeps one that is gone, or
changes its `%{variables}`. Tests leave the language alone, so that they can
compare English text; the one that draws the terminal UI in every language
has a test binary of its own.

The GUI draws Chinese and Hindi with a font of the system (`fonts.rs`, by
family name through `fontdb`), added after egui's own. Without one, the log
says which fonts would do.

### 4.5 Planning

1. Resolve the input with `Resource::parse` and fetch what describes it:
   `issue_years` for a periodical, `oai_record` + `pagination` for a document.
2. Build the plan: for a periodical, one `Issues` call per selected year,
   producing one item per issue (`max_issues` truncates, for test runs). View
   counts are unknown until each issue's `pagination` is fetched during the
   run, so the estimate uses the known average (8 views per issue for the
   periodical sampled) until real numbers replace it. The engine keeps the
   lists until the next resolution, so planning again only asks for years not
   seen yet; another variant only changes the estimate, without any request.
3. Estimate: requests per quota class (metadata calls are `Default`, images
   follow the variant's class), then the slowest of `Quotas::minimum_duration`
   for the images and the texts, `minimum_transfer_duration` for the 15 MB
   per minute of IIIF, and `minimum_duration_overall` for the 150 requests
   per minute shared by everything. The UI shows it before Start and asks for
   confirmation when the variant is `full`, the largest IIIF image.

### 4.6 Run

Items are processed sequentially (the quotas make parallel issues pointless);
views inside an item are fetched with the SDK's bounded concurrency. The
metadata of the next item is asked while the images of the current one are
fetched. Per item:

1. `oai_record` → write `metadata.json` (Dublin Core + typedoc + OCR quality,
   and the variant of the images in the folder).
2. `pagination` → view list with master sizes → update totals.
3. For each view, `download_view` with the chosen variant, a `width:<px>`
   being brought down to the width of the view's master, above which Gallica
   answers 400. Existing files are skipped by the SDK, which is what makes a
   re-run a resume. If the folder holds images of another variant, the new
   ones go to `.replacing-<variant>/` and take their place once complete.
4. Optionally `text` → `text.txt` (plain text since the gateway).
5. Write `done.json` (variant, view count, timestamp). On a later run an item
   with a matching `done.json` is skipped without any request.

Errors on one view are retried by the SDK; a persistent failure marks the item
`Failed` with the message, and the run continues. A refusal (HTTP 403, which
the gateway keeps distinct from the 429 of a quota) is reported as one clear
log line, and the run stops, since every further request would fail the same
way. So do a full disk, a folder that cannot be written and a `Retry-After`
longer than 15 minutes.

### 4.7 Output layout

```
<output_dir>/
  cb327110547 - Les Belles images/        periodical: "<ark> - <title>"
    periodical.json                        years, total issues, DC record
    1921/
      1921-11-03 bpt6k961263c/            "<date> <ark>", date from dayOfYear
        metadata.json
        f0001.jpg … f0008.jpg
        text.txt                           only with save_text
        done.json
  bpt6k961287k - Les Belles images/       single document: same inner layout
```

Titles are sanitised for file systems (no `/ \ : * ? " < > |`, trimmed, at
most 80 characters). A `job.json` at the root of each target directory stores
the plan and settings of the last run so `OpenJob` can restore it, without the
contact address, the quotas and the base URL.

### 4.8 Logging

Everything is logged through `tracing`. `App::log` emits the messages meant
for the user (resolution, plan, failures, run summary) with the `gallica_app`
target; the SDK and the engine log diagnostics under their module targets,
and `log` crate records from dependencies are bridged in. `gallica_core::log`
holds the pieces each front end assembles:

- one filter for every output, from `Verbosity` unless `RUST_LOG` is set:
  normal (app messages at info, the rest at warn), `-v` (info, debug from
  gallica) and `--debug` (debug from everything, dependencies included);
- one line format, `level text`, where diagnostics prefix the text with
  their target;
- outputs: stderr, a `LogBuffer` (the last 500 entries) that the log panels
  show, and a log file.

| Front end | Outputs |
|-----------|---------|
| headless commands | stderr, printed above the progress bars |
| MCP server | stderr (stdout may carry the protocol) |
| terminal UI | log panel, `gallica.log` |
| desktop GUI | log panel, stderr, `gallica-gui.log` |

Log files go to the platform state directory (`~/.local/state/gallica` on
Linux; the local data directory elsewhere) and are truncated at start; their
lines are prefixed with an RFC 3339 timestamp.

## 5. Panels

Both front ends show the same six panels, fed from the same `AppState`:

| Panel | Shows | Actions |
|---|---|---|
| Target | input field, Resolve, resolution status, resolved title/type | SetInput, Resolve |
| Details | years available, issue/view counts, rights, the plan estimate (requests, minimum time, size guess) | — |
| Settings | year range, max issues, variant, output dir, overwrite, save text, contact | Set* |
| Queue | table: date, ark, label, views done/total, status, per-item bar; selection shows the item's error | RetryFailed |
| Progress | overall bar, items and views done, bytes, rate, ETA, quota waits, phase | Start, Pause, Resume, Cancel |
| Log | last N log lines with level (see 4.8) | clear (front end only) |

### 5.1 Terminal layout (minimum 80×24)

```
┌ Target ────────────────────────────────────────────────────────────────────┐
│ > https://gallica.bnf.fr/ark:/12148/cb327110547/      Les Belles images ✓  │
├ Details ──────────────────────────┬ Queue ─────────────────────────────────┤
│ Periodical, 1905–1936, 1186 issues│ date        ark           views  state │
│ Plan: 24 issues, ~192 views       │ 1921-11-03  bpt6k961263c   8/8   done  │
│ highres · 50/min · ≥ 4 min        │ 1921-11-10  bpt6k961264r   3/8   ▇▇▇░░ │
├ Settings ─────────────────────────┤ …                                      │
│ Years  [1921]–[1922]  Max issues []│                                        │
│ Image  (•) highres ( ) width 1000  │                                        │
│        ( ) full                    │                                        │
│ Output ~/Gallica   Overwrite [ ]   │                                        │
├ Progress ──────────────────────────┴────────────────────────────────────────┤
│ Running  ▇▇▇▇▇▇░░░░░░░░ 41%  10/24 issues  83/192 views  1.1 MB/s  ETA 3m │
├ Log ───────────────────────────────────────────────────────────────────────┤
│ 12:01:03 info  bpt6k961264r: 8 views                                       │
│ 12:01:09 warn  quota: waiting 12 s (highres)                               │
└ Tab focus · Enter resolve/edit · s start · p pause · c cancel · ? help · q ┘
```

Keys: `Tab`/`Shift-Tab` move focus between panels, `Enter` activates (resolve
in Target, edit in Settings, show details in Queue), `↑↓` navigate, `s` start,
`p` pause/resume, `c` cancel (confirmation), `r` retry failed, `x` leave the
selected item of the queue out, `?` help
overlay, `/` search (5.3), `q` quit (confirmation while running).
Full-resolution runs open a confirmation dialog with the time estimate.

### 5.2 Desktop layout (eframe)

- `TopBottomPanel::top`: Target (text field, Resolve button, status).
- `SidePanel::left` (resizable): Details above Settings; a native folder
  picker for the output directory (`rfd`, see open questions).
- `CentralPanel`: Queue as a `TableBuilder`. A checkbox leaves an item out of
  the download, also during a run if it has not started. Shift and Ctrl select
  several rows, and the context menu acts on all of them (`list.rs`, shared
  with the documents of the library and the results of the catalogue). The items on disk already with the same
  settings are shown as skipped and do not count in the estimate: the engine
  looks them up when it plans, and again when the variant, the text, the
  overwriting or the folder changes. The row clicked last
  shows its views below, once on disk, in the grid of pages that the library
  uses too (`gallery.rs`); a click opens one in the library.
- `TopBottomPanel::bottom`: Progress with buttons, and a collapsible Log.
- Menu: File (Search the catalogue, Open job, Start or Stop MCP server,
  Settings file location, Quit), Help (About, the BnF quotas page). While the
  MCP server runs, its address shows at the right of the menu bar.

The menu bar starts with a switch between these panels, "Downloads", and the
"Library", which takes the whole window (SPEC-LIBRARY.md, 8.3):

- Documents: the titles on the left, the documents of the one selected, and
  the pages of a document as small images.
- Search the pages: words and filters, the pages found. Ticking some adds them
  to a collection.
- Collections: the pages of each, to take out or export as CSV or JSON.
- A page, opened from any of them: the image with zoom and pan, and beside it
  the tags, the collections, the note (saved when its field or the page is
  left) and the text. `←→` turn the page, `Esc` goes back.

The context menu of a document reads it, opens its folder, makes it the target
or deletes it from the disk, once confirmed and never during a run. Several
documents can be selected and deleted, and the menu of a title deletes all of
them, with the folder if nothing else is in it. What was written about the
pages stays.

Once there is a library, it is scanned when it is first shown, after each run,
and every minute at most while it is shown or items are being downloaded.
Opening a page from the downloads scans as well, and makes the library if there
is none.

### 5.3 Search window

Searching the catalogue is a window over the panels in both interfaces, opened
on demand (`/` in the terminal; the Search button beside the target, or the
File menu, on the desktop). It holds the form (words, title, author, kind of
document, years), the state of the latest search, and one page of results with
their position, ARK, date, type and title. Taking a result (Enter in the
terminal, "Use as target" or a double click on the desktop) closes the window,
puts the address of the result in the target and resolves it; that is refused
during a run. The form is kept when the window closes, and the results stay in
`AppState::search`.

Terminal keys: `↑↓` move between the lines of the form, typing edits the
line, `←→` change the kind, `Enter` searches, `Tab` goes to the results and
back; in the results `↑↓` select, `←→` (or `n`, `p`) turn the page, `Enter`
takes the result, `Esc` closes.

### 5.4 MCP server of the desktop application

File > Start MCP server serves `gallica-mcp` over HTTP on `mcp_listen` of the
settings (`127.0.0.1:8377` when absent), until Stop or the end of the
application. The server has its own `App` and `Engine` but the client of the
application (`Server::beside`), so that what an assistant asks and what the
user downloads count against the same quotas. The settings at the time it
starts are the defaults of its tools. As with `gallica mcp --listen`, a token
in `GALLICA_MCP_TOKEN` is asked of the clients, clients do not choose the
output folder, and full resolution needs `confirm_full`.

Repaints are requested whenever an `Event` arrives, so the UI stays idle
between events.

## 6. Headless commands

```
gallica info <target>                          resolve and print what it is
gallica plan <target> [--years A-B] [--max-issues N] [--variant V]
                                               print the plan and the estimate
gallica download <target> --out DIR [same flags] [--yes] [--save-text]
                                               run with indicatif progress bars
gallica search [WORDS] [--title T] [--author A] [--kind K] [--years A-B]
               [--cql Q] [--start N] [--limit N]
                                               print one page of catalogue results
gallica search-text <target> WORDS [--view N]  print the pages of a document
                                               that match, or the words on a view
gallica library <command>                      what was downloaded: scan, search,
                                               annotate (SPEC-LIBRARY.md, 8.1)
gallica tui [<target>]                         the terminal UI
gallica mcp [--listen ADDR] [--token-file F] [--allowed-host H]
                                               MCP server on stdin and stdout, or HTTP
```

All subcommands read `config.toml` and the `GALLICA_*` variables; `--contact`
is required if neither sets one. `download` refuses full resolution without `--yes` after printing the
estimate. Exit codes: 0 success, 1 some items failed, 2 bad arguments,
3 blocked by Gallica (challenge or 403). `-v` and `--debug` raise the log
level (see 4.8).

`mcp` serves the Model Context Protocol (the `rmcp` crate) with the tools
`search`, `search_text`, `info`, `plan` and `download`, and those of the
library (SPEC-LIBRARY.md, 8.2). They drive one `App` and one `Engine` for the
whole session, one call at a time, so that every call counts against the same
quotas. The settings in force at start are the defaults of each call; what a
call changes is neither kept for the next nor saved. `info` does not build the
plan. `download` returns when the run is over, sends progress notifications to
a client that asked for them, cancels the run when the request is cancelled,
and wants `confirm_full` (or `--yes` at start) for full resolution. Failures
are tool errors; one that comes from a 403 says not to retry. The server is
the `gallica-mcp` crate, which the desktop application starts too (5.4).

With `--listen` the server is reached over HTTP at `/mcp` (Streamable HTTP,
served by axum) instead of the standard streams. An axum layer refuses with 401
any request without `Authorization: Bearer <token>`; the token comes from
`GALLICA_MCP_TOKEN` or `--token-file`, never from the arguments, which other
users of the machine can read. The token is optional: without one the server
warns at start and answers every request; a token that is given but too short
still stops it. The
`Host` of a request must be a local name or one given with `--allowed-host`
(protection against DNS rebinding). All the sessions share the one `App` and
`Engine`. Clients over HTTP cannot set `output_dir`. TLS is left to a reverse
proxy.

## 7. Testing

- `gallica-core`: `App::update` unit tests (pure); engine tests against a
  wiremock Gallica that serves the real fixtures, checking the output layout,
  resume (second run makes no image request), pause/cancel, failure handling.
- `gallica-tui`: render tests with ratatui's `TestBackend` on fixed states
  (snapshot the buffer as text, with `insta`); key handling tests mapping keys to actions.
- `gallica-gui`: compiled and clippy-checked in CI; behaviour lives in the core.
  Manual testing by Matthew, since this environment has no display.
- Live runs: by Matthew, once the BnF answers about automated access.

## 8. Implementation order

1. `gallica-core`: state, actions, `update`, plan/estimate, output layout, job
   file, engine. Tests with the mock server.
2. `gallica` binary, headless subcommands. Usable end to end from a script.
3. `gallica tui`.
4. `gallica-gui`.

## 9. Open questions

1. Folder naming: "`<ark> - <title>`" as above, or title first? ARK first keeps
   folders unique and sortable; title first reads better.
2. Native file dialogs in the GUI need `rfd` (not on blessed.rs, widely used).
   Alternative: a plain text field. Proposal: `rfd`.
3. Should `save_text` also fetch ALTO per view? Deferred; `texteBrut` per issue
   is enough for a first version.
4. GUI binary name: `gallica-gui`, or a single `gallica` binary that opens the
   GUI when launched outside a terminal? Separate binaries keep the GUI's
   dependencies out of the server build. Proposal: separate.
