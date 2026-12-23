//! A Model Context Protocol server, whose tools drive the core like the
//! headless commands do. It is reached on standard input and output
//! ([`serve_stdio`]) or over HTTP ([`http`]), from the `gallica mcp` command
//! or from the desktop application.
//!
//! Standard output may carry the protocol, so nothing here prints to it.

pub mod http;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gallica_core::engine::{EventReceiver, channel};
use gallica_core::gallica::Ark;
use gallica_core::library::{DEFAULT_PAGES, PageCard, PageHit};
use gallica_core::search::MAX_LIMIT;
use gallica_core::{
    Action, App, Command, DocumentKind, Engine, Event, Failure, ItemStatus, LibraryAnswer,
    LibraryRequest, Lookup, PageQuery, Phase, Resolved, SearchPage, SearchRequest, Settings,
    TargetStatus, TextMatches, TextSearchRequest, VariantSpec, format, layout,
};
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::ProgressNotificationParam;
use rmcp::service::RequestContext;
use rmcp::{
    Json, RoleServer, ServerHandler, ServiceExt, schemars, tool, tool_handler, tool_router,
};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

/// Items listed by the `plan` tool; the estimate covers them all.
const MAX_PLAN_ITEMS: usize = 100;
/// Failed items listed by the `download` tool.
const MAX_FAILURES: usize = 50;
/// Matches listed by the `search_text` tool.
const MAX_TEXT_MATCHES: usize = 100;
/// Most pages listed by the `library_search` tool.
const MAX_LIBRARY_PAGES: u32 = 100;
/// Time between two progress notifications of a download.
const PROGRESS_PERIOD: Duration = Duration::from_secs(1);

const BLOCKED_NOTE: &str = "The BnF refuses this client (HTTP 403). Do not retry: nothing will \
    work until the BnF allows it again.";

/// Serves one client on standard input and output until it leaves.
pub async fn serve_stdio(server: Server) -> Result<(), String> {
    let service = server
        .serve(rmcp::transport::stdio())
        .await
        .map_err(|e| e.to_string())?;
    if let Err(e) = service.waiting().await {
        tracing::warn!("the MCP session ended badly: {e}");
    }
    Ok(())
}

/// The MCP server. Its tools share one engine, hence one client and one set
/// of quotas, and run one at a time. So do its clones, which serve the
/// sessions of the HTTP server.
#[derive(Clone)]
pub struct Server {
    session: Arc<Mutex<Session>>,
    /// Full resolution downloads are confirmed in advance (`--yes`).
    yes: bool,
    /// Clients are on another machine: they do not choose where files go.
    remote: bool,
    tool_router: ToolRouter<Server>,
}

impl Server {
    /// Builds the server. `settings` are the defaults of every call. Must be
    /// called from a tokio runtime, which the engine works on.
    pub fn new(settings: Settings, yes: bool) -> Result<Server, String> {
        let (tx, rx) = channel();
        let engine = Engine::new(&settings, tx, tokio::runtime::Handle::current())
            .map_err(|e| e.to_string())?;
        Ok(Server::on(settings, engine, rx, yes))
    }

    /// Builds the server beside an application that runs: its requests go
    /// through `client`, the one of the engine of that application, and so
    /// count against the same quotas. `handle` is the runtime to work on.
    pub fn beside(
        settings: Settings,
        client: gallica_core::gallica::Client,
        handle: tokio::runtime::Handle,
    ) -> Server {
        let (tx, rx) = channel();
        let engine = Engine::with_client(client, tx, handle);
        Server::on(settings, engine, rx, false)
    }

    fn on(settings: Settings, engine: Engine, rx: EventReceiver, yes: bool) -> Server {
        Server {
            session: Arc::new(Mutex::new(Session {
                app: App::new(settings.clone()),
                defaults: settings,
                engine,
                rx,
                failure: None,
                plan_wanted: true,
            })),
            yes,
            remote: false,
            tool_router: Self::tool_router(),
        }
    }

    /// For clients on another machine: the output directory is the one of
    /// the settings, whatever a call asks.
    pub fn remote(mut self) -> Server {
        self.remote = true;
        self
    }
}

/// What every tool takes.
#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub struct TargetParams {
    /// Gallica URL or ARK of a document or of a periodical, e.g.
    /// `https://gallica.bnf.fr/ark:/12148/cb327110547/date` or `bpt6k961263c`.
    pub target: String,
}

/// What a plan depends on.
#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub struct PlanParams {
    /// Gallica URL or ARK of a document or of a periodical.
    pub target: String,
    /// Years of a periodical to keep: a year (`1921`) or a range
    /// (`1921-1925`). All the years when absent.
    pub years: Option<String>,
    /// Keep only the first N issues.
    pub max_issues: Option<usize>,
    /// Image variant: `highres` (default), `medres`, `lowres`, `thumbnail`,
    /// `width:<px>` or `full`. The last two fall under a quota of 15 MB per
    /// minute and are much slower.
    pub variant: Option<String>,
    /// Also save the plain text of each issue (quota of 6 per minute).
    pub save_text: Option<bool>,
}

/// What a download depends on.
#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub struct DownloadParams {
    /// What to download, as for the plan.
    #[serde(flatten)]
    pub plan: PlanParams,
    /// Output directory. The one of the settings when absent. Not accepted
    /// by a server reached over HTTP.
    pub output_dir: Option<String>,
    /// Fetch again the files that exist. Without it they are skipped, which
    /// is how a download resumes.
    pub overwrite: Option<bool>,
    /// Needed with the `full` variant, once the user has seen the estimate
    /// of the plan and agreed to it.
    pub confirm_full: Option<bool>,
}

/// A resolved target.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct TargetInfo {
    /// `periodical` or `document`.
    pub kind: String,
    /// The ARK name.
    pub ark: String,
    /// Address on Gallica.
    pub url: String,
    /// Title, when known.
    pub title: Option<String>,
    /// One line description.
    pub summary: String,
    /// Periodical: the years with issues online.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub years: Vec<u16>,
    /// Periodical: the number of issues online.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_issues: Option<u32>,
    /// Document: the date of the record.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    /// Document: its type (`fascicule`, `monographie`...).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub document_type: Option<String>,
    /// Document: the number of views (page images).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub views: Option<u32>,
    /// Document: the rights statements.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rights: Vec<String>,
}

impl TargetInfo {
    fn new(resolved: &Resolved) -> TargetInfo {
        let ark = resolved.ark();
        let mut info = TargetInfo {
            kind: String::new(),
            ark: ark.name().to_string(),
            url: ark.gallica_url().to_string(),
            title: resolved.title().map(str::to_string),
            summary: resolved.summary(),
            years: vec![],
            total_issues: None,
            date: None,
            document_type: None,
            views: None,
            rights: vec![],
        };
        match resolved {
            Resolved::Periodical {
                years,
                total_issues,
                ..
            } => {
                info.kind = "periodical".into();
                info.years = years.clone();
                info.total_issues = *total_issues;
            }
            Resolved::Document {
                date,
                typedoc,
                views,
                rights,
                ..
            } => {
                info.kind = "document".into();
                info.date = date.clone();
                info.document_type = typedoc.clone();
                info.views = Some(*views);
                info.rights = rights.clone();
            }
        }
        info
    }
}

/// What a download would fetch and what it would cost.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct PlanReport {
    /// The target.
    pub target: TargetInfo,
    /// The image variant.
    pub variant: String,
    /// What the variant is, and its quota.
    pub variant_description: String,
    /// Where the files would go.
    pub output_dir: String,
    /// Number of items: issues of a periodical, or the one document.
    pub items_total: usize,
    /// How many of them are on disk already with these settings. They are not
    /// downloaded again, and what follows is about the others.
    pub items_downloaded: usize,
    /// Number of views. A guess when `views_known` is false.
    pub views: u64,
    /// Whether `views` was counted rather than guessed.
    pub views_known: bool,
    /// Metadata requests.
    pub metadata_requests: u64,
    /// Image requests.
    pub image_requests: u64,
    /// Text requests.
    pub text_requests: u64,
    /// A guess of the size of the download, in bytes.
    pub bytes_guess: u64,
    /// The least time the download takes under the quotas of the BnF.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub minimum_seconds: Option<u64>,
    /// The estimate in words.
    pub summary: String,
    /// The first items.
    pub items: Vec<PlanEntry>,
    /// Items left out of `items`.
    pub items_omitted: usize,
}

/// One item of a plan.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct PlanEntry {
    /// Whether it is on disk already with these settings.
    pub downloaded: bool,
    /// The ARK name.
    pub ark: String,
    /// Date of the issue, or its year.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    /// Label.
    pub label: String,
    /// Number of views, when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub views: Option<u32>,
}

/// A search of the catalogue. The criteria given must all hold, and one at
/// least is needed.
#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub struct SearchParams {
    /// Words to find anywhere: in the record or in the text of the documents.
    pub text: Option<String>,
    /// Words of the title.
    pub title: Option<String>,
    /// Words of the name of an author.
    pub author: Option<String>,
    /// Kind of document: `book`, `periodical`, `manuscript`, `image`, `map`,
    /// `score`, `sound`, `object` or `video`.
    pub kind: Option<String>,
    /// Years of publication: a year (`1921`) or a range (`1921-1925`).
    pub years: Option<String>,
    /// A CQL query of the SRU service of Gallica, sent as it is instead of
    /// the criteria above, e.g. `dc.title adj "le petit journal"`.
    pub cql: Option<String>,
    /// Position of the first result, from 1. Give the `next_start` of an
    /// answer to read the page after it.
    pub start: Option<u32>,
    /// Number of results: 20 when absent, 50 at most.
    pub limit: Option<u32>,
}

/// One page of results of a catalogue search.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct SearchReport {
    /// The CQL query that was sent.
    pub cql: String,
    /// Number of results in all.
    pub total: u32,
    /// Position of the first result of this page.
    pub start: u32,
    /// The `start` of the next page, when there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_start: Option<u32>,
    /// The results of this page.
    pub results: Vec<SearchEntry>,
    /// What Gallica had to say about the query.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<String>,
}

/// One result of a catalogue search.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct SearchEntry {
    /// The ARK name, which the other tools take as a target. That of a
    /// periodical stands for all its issues.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ark: Option<String>,
    /// Address on Gallica.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Title.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Authors.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub authors: Vec<String>,
    /// Date, as the record gives it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    /// Publisher.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub publisher: Option<String>,
    /// Type of document (`monographie`, `fascicule`...).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub document_type: Option<String>,
    /// Languages.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub languages: Vec<String>,
    /// Number of views, when the record says.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub views: Option<u32>,
}

impl SearchReport {
    fn new(page: &SearchPage) -> SearchReport {
        SearchReport {
            cql: page.cql.clone(),
            total: page.total,
            start: page.start,
            next_start: page.next,
            results: page
                .hits
                .iter()
                .map(|hit| SearchEntry {
                    ark: hit.ark.as_ref().map(|ark| ark.name().to_string()),
                    url: hit.ark.as_ref().map(|ark| ark.gallica_url().to_string()),
                    title: hit.title.clone(),
                    authors: hit.authors.clone(),
                    date: hit.date.clone(),
                    publisher: hit.publisher.clone(),
                    document_type: hit.typedoc.clone(),
                    languages: hit.languages.clone(),
                    views: hit.views,
                })
                .collect(),
            diagnostics: page.diagnostics.clone(),
        }
    }
}

/// A search in the text of one document.
#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub struct TextSearchParams {
    /// Gallica URL or ARK of a document that has text: a book, or one issue
    /// of a periodical (not the periodical itself).
    pub target: String,
    /// The words to find.
    pub query: String,
    /// A view number. With it, the answer gives the place of each word found
    /// on the image of that view instead of an excerpt per page.
    pub view: Option<u32>,
}

/// The matches of a search in the text of a document.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct TextSearchReport {
    /// The ARK name of the document.
    pub ark: String,
    /// The words searched.
    pub query: String,
    /// The view searched, if one was given.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub view: Option<u32>,
    /// Number of pages that match, or of words found on the view.
    pub count: u32,
    /// The first matches.
    pub matches: Vec<TextMatchEntry>,
    /// Matches left out of `matches`.
    pub matches_omitted: usize,
}

/// A page that matches, or a view with the words found on it.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct TextMatchEntry {
    /// The view number, to give to `search_text` for the place of the words.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub view: Option<u32>,
    /// The text around the words.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub excerpt: String,
    /// The words found, as the text spells them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub found: Vec<String>,
    /// Width of the full image, in pixels, when searching one view.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_width: Option<u32>,
    /// Height of the full image.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_height: Option<u32>,
    /// Where the words are on the full image, when searching one view.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub boxes: Vec<WordPlace>,
}

/// The place of a word on the full image, in pixels.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct WordPlace {
    /// Left edge.
    pub x: u32,
    /// Top edge.
    pub y: u32,
    /// Width.
    pub width: u32,
    /// Height.
    pub height: u32,
}

impl TextSearchReport {
    fn new(matches: &TextMatches) -> TextSearchReport {
        TextSearchReport {
            ark: matches
                .ark
                .as_ref()
                .map(|ark| ark.name().to_string())
                .unwrap_or_default(),
            query: matches.query.clone(),
            view: matches.view,
            count: matches.count,
            matches: matches
                .matches
                .iter()
                .take(MAX_TEXT_MATCHES)
                .map(|m| TextMatchEntry {
                    view: m.page.or(matches.view),
                    excerpt: m.excerpt.clone(),
                    found: m.highlights.clone(),
                    image_width: m.page_width,
                    image_height: m.page_height,
                    boxes: m
                        .words
                        .iter()
                        .map(|w| WordPlace {
                            x: w.x,
                            y: w.y,
                            width: w.width,
                            height: w.height,
                        })
                        .collect(),
                })
                .collect(),
            matches_omitted: matches.matches.len().saturating_sub(MAX_TEXT_MATCHES),
        }
    }
}

/// How a download ended.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct DownloadReport {
    /// `finished`, `cancelled` or `stopped` (see `error`).
    pub outcome: String,
    /// The run in words.
    pub summary: String,
    /// Folder of the target, where the files are.
    pub directory: String,
    /// Items finished: done, already there or failed.
    pub items_done: usize,
    /// Items in the plan.
    pub items_total: usize,
    /// Items that failed. Calling again retries them and skips the rest.
    pub items_failed: u32,
    /// Views fetched or already there.
    pub views_done: u64,
    /// Views fetched by this call.
    pub views_fetched: u64,
    /// Bytes written by this call.
    pub bytes: u64,
    /// Why the run stopped early.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The first failed items.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub failures: Vec<ItemFailure>,
}

/// An item that failed.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ItemFailure {
    /// The ARK name.
    pub ark: String,
    /// Why.
    pub error: String,
}

/// What to look for in the library.
#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub struct LibrarySearchParams {
    /// Words of the text of the pages, which must all be there. Accents and
    /// plurals do not matter. `"several words"` in quotes are looked for
    /// together, and `chev*` finds what starts with it. May be left out when
    /// another criterion is given.
    pub query: Option<String>,
    /// Only in this document or periodical: an ARK, a Gallica URL, or words
    /// of the title.
    pub within: Option<String>,
    /// Only these years: a year (`1921`) or a range (`1921-1925`).
    pub years: Option<String>,
    /// Only pages the user gave this tag.
    pub tag: Option<String>,
    /// Only pages of this collection of the user.
    pub collection: Option<String>,
    /// Position of the first result, from 1.
    pub start: Option<u32>,
    /// Number of results: 20 by default, 100 at most.
    pub limit: Option<u32>,
}

/// Which page of the library.
#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
pub struct LibraryPageParams {
    /// Gallica URL or ARK of the document.
    pub target: String,
    /// The view. Not needed with the URL of a page.
    pub view: Option<u32>,
}

/// Pages found in the library.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct LibrarySearchReport {
    /// All the results, those not listed included.
    pub total: u64,
    /// Position of the next result, if there are more.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<u32>,
    /// The results, best first.
    pub pages: Vec<LibraryHit>,
}

/// A page found in the library.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct LibraryHit {
    /// ARK name of the document.
    pub ark: String,
    /// The view. Missing when the text of the document is not cut in pages:
    /// the words are then somewhere in it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub view: Option<u32>,
    /// Address on Gallica, to cite.
    pub url: String,
    /// Title of the document.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Its date.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    /// The text around the words found, which are between brackets.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub excerpt: Option<String>,
}

impl From<PageHit> for LibraryHit {
    fn from(hit: PageHit) -> LibraryHit {
        LibraryHit {
            ark: hit.ark,
            view: hit.view,
            url: hit.url,
            title: hit.title,
            date: hit.date,
            excerpt: hit.excerpt,
        }
    }
}

/// All that the library knows of a page.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct LibraryPageReport {
    /// ARK name of the document.
    pub ark: String,
    /// The view.
    pub view: u32,
    /// Address on Gallica, to cite.
    pub url: String,
    /// Title of the document.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Its date.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    /// Page number printed on the page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// The image, relative to the output directory of the server.
    pub path: String,
    /// Tags of the user.
    pub tags: Vec<String>,
    /// Collections of the user it is in.
    pub collections: Vec<String>,
    /// Note of the user.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The text of Gallica (OCR), if it was saved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

impl From<PageCard> for LibraryPageReport {
    fn from(card: PageCard) -> LibraryPageReport {
        LibraryPageReport {
            ark: card.ark,
            view: card.view,
            url: card.url,
            title: card.title,
            date: card.date,
            label: card.label,
            path: card.path,
            tags: card.tags,
            collections: card.collections,
            note: card.note,
            text: card.text,
        }
    }
}

#[tool_router]
impl Server {
    /// Search the catalogue of Gallica for documents and periodicals, by
    /// words, title, author, kind and years of publication. Returns one page
    /// of results with their ARKs, which the other tools take as targets.
    /// Costs one request, under a quota of 10 searches per minute.
    #[tool(annotations(title = "Search Gallica", read_only_hint = true))]
    pub async fn search(
        &self,
        Parameters(params): Parameters<SearchParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<SearchReport>, String> {
        let defaults = SearchRequest::default();
        let request = SearchRequest {
            text: params.text.unwrap_or_default(),
            title: params.title.unwrap_or_default(),
            author: params.author.unwrap_or_default(),
            kind: match params.kind.as_deref().map(str::trim) {
                Some(kind) if !kind.is_empty() => Some(kind.parse::<DocumentKind>()?),
                _ => None,
            },
            years: match params.years.as_deref() {
                Some(years) => format::parse_years(years)?,
                None => None,
            },
            cql: params.cql,
            start: params.start.unwrap_or(defaults.start).max(1),
            limit: params.limit.unwrap_or(defaults.limit).clamp(1, MAX_LIMIT),
        };
        let mut session = self.session.lock().await;
        session.search(request, &context).await.map(Json)
    }

    /// Search the text of one document (a book, or one issue of a
    /// periodical) and list the pages where the words are, with an excerpt.
    /// Given a view number, say instead where the words are on its image.
    /// Works on documents that have text (OCR). Costs one request.
    #[tool(annotations(title = "Search the text of a Gallica document", read_only_hint = true))]
    pub async fn search_text(
        &self,
        Parameters(params): Parameters<TextSearchParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<TextSearchReport>, String> {
        let request = TextSearchRequest {
            target: params.target,
            query: params.query,
            view: params.view,
        };
        let mut session = self.session.lock().await;
        session.search_text(request, &context).await.map(Json)
    }

    /// Resolve a Gallica URL or ARK and say what it is: a periodical with
    /// its years and number of issues, or a document with its title, date,
    /// type and number of views. Costs one or two requests.
    #[tool(annotations(title = "Describe a Gallica target", read_only_hint = true))]
    pub async fn info(
        &self,
        Parameters(params): Parameters<TargetParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<TargetInfo>, String> {
        let mut session = self.session.lock().await;
        let settings = session.defaults.clone();
        session
            .prepare(&params.target, settings, false, &context)
            .await?;
        session.target_info().map(Json)
    }

    /// List what a download of the target would fetch, and estimate its
    /// requests, size and least duration under the quotas of the BnF. Writes
    /// nothing. Call it before `download`, and narrow a periodical with
    /// `years`: planning costs one request per year.
    #[tool(annotations(title = "Plan a Gallica download", read_only_hint = true))]
    pub async fn plan(
        &self,
        Parameters(params): Parameters<PlanParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<PlanReport>, String> {
        let mut session = self.session.lock().await;
        let settings = session.settings_for(&params)?;
        session
            .prepare(&params.target, settings, true, &context)
            .await?;
        session.plan_report().map(Json)
    }

    /// Download the page images of a document, or of the issues of a
    /// periodical, to the local disk. Returns when the download is over,
    /// which can take hours for a periodical: the quotas of the BnF are
    /// observed and cannot be raised. Files already there are skipped, so
    /// calling again with the same arguments resumes a download that was
    /// cancelled or that failed in part.
    #[tool(annotations(title = "Download from Gallica", destructive_hint = false))]
    pub async fn download(
        &self,
        Parameters(params): Parameters<DownloadParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<DownloadReport>, String> {
        let output_dir = params.output_dir.as_deref().map(str::trim);
        if self.remote && output_dir.is_some_and(|dir| !dir.is_empty()) {
            return Err(
                "This server does not let its clients choose the output directory: leave \
                 output_dir out. The answer says where the files are."
                    .into(),
            );
        }
        let mut session = self.session.lock().await;
        let mut settings = session.settings_for(&params.plan)?;
        if let Some(dir) = output_dir
            && !dir.is_empty()
        {
            settings.output_dir = PathBuf::from(dir);
        }
        if let Some(overwrite) = params.overwrite {
            settings.overwrite = overwrite;
        }
        if !settings.has_contact() {
            return Err(
                "A contact address is required to download: it is sent to Gallica with every \
                 request. Ask the user to set `contact` in the settings file, or to start the \
                 server with --contact."
                    .into(),
            );
        }
        session
            .prepare(&params.plan.target, settings, true, &context)
            .await?;
        if session.app.state.settings.variant.is_full_resolution()
            && !(self.yes || params.confirm_full == Some(true))
        {
            return Err(format!(
                "The largest images are limited to 15 MB per minute by the BnF, about 10 pages. \
                 {} Show this to the user, and call again with confirm_full once they agree.",
                session.plan_report()?.summary
            ));
        }
        session.download(&context).await.map(Json)
    }

    /// Search the pages already downloaded, on the local disk: their text,
    /// and the tags and collections of the user. Contacts nobody and costs
    /// no request. The user updates this library with `gallica library scan`.
    #[tool(annotations(title = "Search the local library", read_only_hint = true))]
    pub async fn library_search(
        &self,
        Parameters(params): Parameters<LibrarySearchParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<LibrarySearchReport>, String> {
        let query = PageQuery {
            words: params.query.unwrap_or_default(),
            within: params.within,
            years: match params.years.as_deref() {
                Some(years) => format::parse_years(years)?,
                None => None,
            },
            tag: params.tag,
            collection: params.collection,
            start: params.start.unwrap_or(1).max(1),
            limit: params
                .limit
                .unwrap_or(DEFAULT_PAGES)
                .clamp(1, MAX_LIBRARY_PAGES),
        };
        let mut session = self.session.lock().await;
        match session
            .library(LibraryRequest::Search(query), &context)
            .await?
        {
            LibraryAnswer::Pages(results) => Ok(Json(LibrarySearchReport {
                total: results.total,
                next: results.next(),
                pages: results.hits.into_iter().map(LibraryHit::from).collect(),
            })),
            _ => Err("The library gave another answer.".into()),
        }
    }

    /// Read one page of the local library: its text, and the tags, note and
    /// collections of the user. Contacts nobody and costs no request.
    #[tool(annotations(title = "Read a page of the local library", read_only_hint = true))]
    pub async fn library_page(
        &self,
        Parameters(params): Parameters<LibraryPageParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<LibraryPageReport>, String> {
        let ark = Ark::parse(&params.target).map_err(|e| e.to_string())?;
        let view = params
            .view
            .or(ark.page())
            .ok_or("Give the view: the URL has none.")?;
        let mut session = self.session.lock().await;
        match session
            .library(LibraryRequest::Page(ark, view), &context)
            .await?
        {
            LibraryAnswer::Page(card) => Ok(Json((*card).into())),
            _ => Err("The library gave another answer.".into()),
        }
    }
}

#[tool_handler(
    router = self.tool_router,
    name = "gallica",
    instructions = "Downloads documents and periodicals from Gallica, the digital library of the \
        BnF. Targets are Gallica URLs or ARKs: `search` finds them in the catalogue, and \
        `search_text` finds words in the text of one document. Use `info` to see what a target \
        is, `plan` to see what a download would fetch and how long it takes, then `download`. \
        `library_search` and `library_page` read what is downloaded already, at no cost. \
        Every other request \
        counts against the quotas the BnF publishes, which this server observes by waiting: \
        calls run one at a time and a large download is slow by design. Do not call the tools \
        in a loop, and stop when a tool reports that the BnF refuses the client."
)]
impl ServerHandler for Server {}

/// The application and its engine, used by one tool call at a time.
struct Session {
    /// The settings of the server, which each call starts from.
    defaults: Settings,
    app: App,
    engine: Engine,
    rx: EventReceiver,
    /// The latest failure reported by the engine.
    failure: Option<Failure>,
    /// Whether the call needs the plan, which follows resolution otherwise.
    plan_wanted: bool,
}

impl Session {
    /// The settings of the server with those of a call.
    fn settings_for(&self, params: &PlanParams) -> Result<Settings, String> {
        let mut settings = self.defaults.clone();
        if let Some(years) = params.years.as_deref() {
            let years = format::parse_years(years)?;
            if years.is_some() {
                settings.years = years;
            }
        }
        if let Some(n) = params.max_issues.filter(|n| *n > 0) {
            settings.max_issues = Some(n);
        }
        if let Some(variant) = params.variant.as_deref() {
            settings.variant = variant.trim().parse::<VariantSpec>()?;
        }
        if let Some(save_text) = params.save_text {
            settings.save_text = save_text;
        }
        Ok(settings)
    }

    fn act(&mut self, action: Action) {
        let commands = self.app.update(action);
        self.execute(commands);
    }

    fn handle(&mut self, event: Event) {
        match &event {
            Event::Blocked(message) => {
                self.failure = Some(Failure {
                    message: message.clone(),
                    blocked: true,
                });
            }
            Event::Resolved { result: Err(e), .. } | Event::Planned { result: Err(e), .. } => {
                self.failure = Some(e.clone());
            }
            _ => {}
        }
        let commands = self.app.apply(event);
        self.execute(commands);
    }

    fn execute(&mut self, commands: Vec<Command>) {
        for command in commands {
            match command {
                // The settings of a call are not to keep.
                Command::SaveSettings(_) => {}
                // A plan nobody asked for would cost requests.
                Command::BuildPlan { .. } if !self.plan_wanted => {}
                command => self.engine.execute(command),
            }
        }
    }

    /// `true` between the start of a run and its end.
    fn run_pending(&self) -> bool {
        let progress = &self.app.state.run.progress;
        progress.started_at.is_some() && progress.finished_at.is_none()
    }

    /// Ends what a call that did not return may have left: answers not read
    /// and a run still going.
    async fn settle(&mut self) {
        while let Ok(event) = self.rx.try_recv() {
            self.handle(event);
        }
        if self.run_pending() {
            self.act(Action::Cancel);
            self.engine.execute(Command::Cancel);
            while self.run_pending() {
                let Some(event) = self.rx.recv().await else {
                    break;
                };
                self.handle(event);
            }
        }
    }

    /// Handles the next event, unless the request is cancelled first.
    async fn next(&mut self, context: &RequestContext<RoleServer>) -> Result<(), String> {
        tokio::select! {
            event = self.rx.recv() => {
                self.handle(event.ok_or("The engine stopped.")?);
                Ok(())
            }
            _ = context.ct.cancelled() => Err("Cancelled.".into()),
        }
    }

    /// Searches the catalogue.
    async fn search(
        &mut self,
        request: SearchRequest,
        context: &RequestContext<RoleServer>,
    ) -> Result<SearchReport, String> {
        self.settle().await;
        self.act(Action::Search(request));
        loop {
            match &self.app.state.search.catalogue {
                Lookup::Done(page) => return Ok(SearchReport::new(page)),
                Lookup::Failed(failure) => return Err(explain("The search failed", failure)),
                Lookup::Idle | Lookup::Running => self.next(context).await?,
            }
        }
    }

    /// Searches the text of a document.
    async fn search_text(
        &mut self,
        request: TextSearchRequest,
        context: &RequestContext<RoleServer>,
    ) -> Result<TextSearchReport, String> {
        self.settle().await;
        self.act(Action::SearchText(request));
        loop {
            match &self.app.state.search.text {
                Lookup::Done(matches) => return Ok(TextSearchReport::new(matches)),
                Lookup::Failed(failure) => {
                    return Err(explain("The search in the text failed", failure));
                }
                Lookup::Idle | Lookup::Running => self.next(context).await?,
            }
        }
    }

    /// Asks the library of the output directory of the server.
    async fn library(
        &mut self,
        request: LibraryRequest,
        context: &RequestContext<RoleServer>,
    ) -> Result<LibraryAnswer, String> {
        self.settle().await;
        // The call before may have downloaded to another directory.
        self.app.state.settings = self.defaults.clone();
        let topic = request.topic();
        self.act(Action::Library(request));
        loop {
            match self.app.state.library.outcome(topic) {
                Some(Ok(answer)) => return Ok(answer),
                Some(Err(failure)) => return Err(failure.message),
                None => self.next(context).await?,
            }
        }
    }

    /// Resolves the target with these settings and, if `plan` is set, waits
    /// for the plan.
    async fn prepare(
        &mut self,
        target: &str,
        settings: Settings,
        plan: bool,
        context: &RequestContext<RoleServer>,
    ) -> Result<(), String> {
        let target = target.trim();
        if target.is_empty() {
            return Err("The target is empty: give a Gallica URL or an ARK.".into());
        }
        self.settle().await;
        self.failure = None;
        self.plan_wanted = plan;
        self.app.state.settings = settings;
        self.act(Action::SetInput(target.to_string()));
        self.act(Action::Resolve);
        loop {
            tokio::select! {
                event = self.rx.recv() => {
                    let Some(event) = event else {
                        return Err("The engine stopped.".into());
                    };
                    self.handle(event);
                }
                _ = context.ct.cancelled() => {
                    // Stops the resolution or the planning.
                    self.engine.execute(Command::Quit);
                    return Err("Cancelled.".into());
                }
            }
            let state = &self.app.state;
            match (&state.target.status, &state.run.phase) {
                (TargetStatus::Failed(message), _) => {
                    return Err(self.failed("Could not resolve the target", message));
                }
                (TargetStatus::Resolved, _) if !plan => return Ok(()),
                (TargetStatus::Resolved, Phase::Ready) => return Ok(()),
                (TargetStatus::Resolved, Phase::Idle) if state.plan.is_none() => {
                    let message = self.failure.as_ref().map_or("", |f| f.message.as_str());
                    return Err(self.failed("Could not build the plan", message));
                }
                _ => {}
            }
        }
    }

    /// An error message, which says so when the BnF blocks the client.
    fn failed(&self, what: &str, message: &str) -> String {
        if self.failure.as_ref().is_some_and(|f| f.blocked) {
            format!("{what}: {message}. {BLOCKED_NOTE}")
        } else {
            format!("{what}: {message}")
        }
    }

    fn target_info(&self) -> Result<TargetInfo, String> {
        let resolved = self.app.state.target.resolved.as_ref();
        resolved
            .map(TargetInfo::new)
            .ok_or_else(|| "The target is not resolved.".to_string())
    }

    fn plan_report(&self) -> Result<PlanReport, String> {
        let state = &self.app.state;
        let plan = state.plan.as_ref().ok_or("There is no plan.")?;
        let settings = &state.settings;
        let est = &plan.estimate;
        let mut summary = format!(
            "{} items, {}{} views as {}: {} metadata + {} image{} requests, about {}",
            est.items,
            if est.views_known { "" } else { "about " },
            format::count(est.views),
            settings.variant,
            format::count(est.metadata_requests),
            format::count(est.image_requests),
            if est.text_requests > 0 {
                format!(" + {} text", est.text_requests)
            } else {
                String::new()
            },
            format::bytes(est.bytes_guess),
        );
        let minimum = est.minimum.filter(|d| *d > Duration::ZERO);
        if let Some(d) = minimum {
            summary.push_str(&format!(
                ", at least {} under the BnF quotas",
                format::duration(d)
            ));
        }
        summary.push('.');
        if state.present_count() > 0 {
            summary.push_str(&format!(
                " {} more are already downloaded.",
                state.present_count()
            ));
        }
        Ok(PlanReport {
            target: self.target_info()?,
            variant: settings.variant.to_string(),
            variant_description: settings.variant.description(),
            output_dir: settings.output_dir.display().to_string(),
            items_total: plan.items.len(),
            items_downloaded: state.present_count(),
            views: est.views,
            views_known: est.views_known,
            metadata_requests: est.metadata_requests,
            image_requests: est.image_requests,
            text_requests: est.text_requests,
            bytes_guess: est.bytes_guess,
            minimum_seconds: minimum.map(|d| d.as_secs()),
            summary,
            items: plan
                .items
                .iter()
                .take(MAX_PLAN_ITEMS)
                .map(|item| PlanEntry {
                    downloaded: state.is_present(item.id),
                    ark: item.ark.name().to_string(),
                    date: item
                        .date
                        .map(|d| d.to_string())
                        .or_else(|| item.year.map(|y| y.to_string())),
                    label: item.label.clone(),
                    views: item.views,
                })
                .collect(),
            items_omitted: plan.items.len().saturating_sub(MAX_PLAN_ITEMS),
        })
    }

    /// Runs the plan to its end. The client follows it through progress
    /// notifications, if it asked for them, and stops it by cancelling the
    /// request.
    async fn download(
        &mut self,
        context: &RequestContext<RoleServer>,
    ) -> Result<DownloadReport, String> {
        self.act(Action::Start);
        if !self.run_pending() {
            return Err("The download could not start.".into());
        }
        let token = context.meta.get_progress_token();
        let mut ticker = tokio::time::interval(PROGRESS_PERIOD);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut cancelled = false;
        while self.run_pending() {
            tokio::select! {
                event = self.rx.recv() => {
                    let Some(event) = event else { break };
                    self.handle(event);
                }
                _ = context.ct.cancelled(), if !cancelled => {
                    cancelled = true;
                    self.act(Action::Cancel);
                }
                _ = ticker.tick(), if token.is_some() => {
                    if let Some(token) = &token {
                        let run = &self.app.state.run;
                        let mut progress =
                            ProgressNotificationParam::new(token.clone(), run.progress.views_done as f64)
                                .with_message(run.status_line(", "));
                        if let Some(total) = run.progress.views_total {
                            progress = progress.with_total(total as f64);
                        }
                        let _ = context.peer.notify_progress(progress).await;
                    }
                }
            }
        }

        let state = &self.app.state;
        let run = &state.run;
        let progress = &run.progress;
        let stopped = match &run.phase {
            Phase::Failed(message) => Some(message.clone()),
            _ => None,
        };
        if let Some(message) = &stopped
            && self.failure.as_ref().is_some_and(|f| f.blocked)
        {
            return Err(format!(
                "{message} {BLOCKED_NOTE} Before that: {}.",
                progress.summary()
            ));
        }
        let failures = match &state.plan {
            Some(plan) => run
                .items
                .iter()
                .zip(&plan.items)
                .filter(|(item, _)| item.status == ItemStatus::Failed)
                .take(MAX_FAILURES)
                .map(|(item, planned)| ItemFailure {
                    ark: planned.ark.name().to_string(),
                    error: item.error.clone().unwrap_or_default(),
                })
                .collect(),
            None => vec![],
        };
        let outcome = match (&stopped, cancelled) {
            (Some(_), _) => "stopped",
            (None, true) => "cancelled",
            (None, false) => "finished",
        };
        let directory = match &state.target.resolved {
            Some(resolved) => layout::target_dir(&state.settings.output_dir, resolved),
            None => state.settings.output_dir.clone(),
        };
        Ok(DownloadReport {
            outcome: outcome.into(),
            summary: progress.summary(),
            directory: directory.display().to_string(),
            items_done: progress.items_done,
            items_total: progress.items_total,
            items_failed: progress.failed_items,
            views_done: progress.views_done,
            views_fetched: progress.views_fetched,
            bytes: progress.bytes,
            error: stopped,
            failures,
        })
    }
}

/// An error message, which says so when the BnF blocks the client.
fn explain(what: &str, failure: &Failure) -> String {
    if failure.blocked {
        format!("{what}: {}. {BLOCKED_NOTE}", failure.message)
    } else {
        format!("{what}: {}", failure.message)
    }
}
