//! Searching: the catalogue of Gallica, and the text of one document.
//!
//! A front end states a [`SearchRequest`] or a [`TextSearchRequest`] through
//! an action and finds the answer in [`Searches`]. Both are independent of
//! the target, of the plan and of a run in progress.

use std::borrow::Cow;
use std::fmt;
use std::str::FromStr;

use gallica::Ark;
use gallica::document::{ContentMatch, ContentSearchResults};
use gallica::sru::{self, Cql, Relation, SearchRecord, SearchResults};
use rust_i18n::t;

use crate::format;
use crate::messages::Failure;

/// Results asked for when a request does not say.
pub const DEFAULT_LIMIT: u32 = 20;
/// The most results Gallica gives at once.
pub const MAX_LIMIT: u32 = sru::MAX_RECORDS_PER_PAGE;

/// A kind of document, as the catalogue types them (`dc.type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DocumentKind {
    /// Books (`monographie`).
    Book,
    /// Newspapers and journals (`fascicule`).
    Periodical,
    /// Manuscripts (`manuscrit`).
    Manuscript,
    /// Prints, photographs, posters (`image`).
    Image,
    /// Maps (`carte`).
    Map,
    /// Sheet music (`partition`).
    Score,
    /// Sound recordings (`sonore`).
    Sound,
    /// Objects (`objet`).
    Object,
    /// Videos (`video`).
    Video,
}

impl DocumentKind {
    /// Every kind, for menus.
    pub const ALL: [DocumentKind; 9] = [
        DocumentKind::Book,
        DocumentKind::Periodical,
        DocumentKind::Manuscript,
        DocumentKind::Image,
        DocumentKind::Map,
        DocumentKind::Score,
        DocumentKind::Sound,
        DocumentKind::Object,
        DocumentKind::Video,
    ];

    /// The name of the kind, which reads back with [`FromStr`].
    pub fn name(self) -> &'static str {
        match self {
            DocumentKind::Book => "book",
            DocumentKind::Periodical => "periodical",
            DocumentKind::Manuscript => "manuscript",
            DocumentKind::Image => "image",
            DocumentKind::Map => "map",
            DocumentKind::Score => "score",
            DocumentKind::Sound => "sound",
            DocumentKind::Object => "object",
            DocumentKind::Video => "video",
        }
    }

    /// The kind after (`forward`) or before this choice, in menu order, where
    /// "any kind" (`None`) sits between the last and the first.
    pub fn cycle(current: Option<DocumentKind>, forward: bool) -> Option<DocumentKind> {
        let all = DocumentKind::ALL;
        let choices = all.len() + 1;
        let index = match current {
            None => 0,
            Some(kind) => 1 + all.iter().position(|k| *k == kind).unwrap_or(0),
        };
        let next = if forward {
            (index + 1) % choices
        } else {
            (index + choices - 1) % choices
        };
        next.checked_sub(1).map(|i| all[i])
    }

    /// Its name in the language of the user, where [`DocumentKind::name`] is
    /// what the command line and the tools read.
    pub fn label(self) -> Cow<'static, str> {
        match self {
            DocumentKind::Book => t!("book"),
            DocumentKind::Periodical => t!("periodical"),
            DocumentKind::Manuscript => t!("manuscript"),
            DocumentKind::Image => t!("image"),
            DocumentKind::Map => t!("map"),
            DocumentKind::Score => t!("score"),
            DocumentKind::Sound => t!("sound"),
            DocumentKind::Object => t!("object"),
            DocumentKind::Video => t!("video"),
        }
    }

    /// The value of `dc.type` in the catalogue.
    pub fn dc_type(self) -> &'static str {
        match self {
            DocumentKind::Book => "monographie",
            DocumentKind::Periodical => "fascicule",
            DocumentKind::Manuscript => "manuscrit",
            DocumentKind::Image => "image",
            DocumentKind::Map => "carte",
            DocumentKind::Score => "partition",
            DocumentKind::Sound => "sonore",
            DocumentKind::Object => "objet",
            DocumentKind::Video => "video",
        }
    }
}

impl fmt::Display for DocumentKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for DocumentKind {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim();
        DocumentKind::ALL
            .into_iter()
            .find(|k| s.eq_ignore_ascii_case(k.name()) || s.eq_ignore_ascii_case(k.dc_type()))
            .ok_or_else(|| {
                let names: Vec<&str> = DocumentKind::ALL.iter().map(|k| k.name()).collect();
                t!(
                    "unknown kind \"%{kind}\": expected %{kinds}",
                    kind = s,
                    kinds = names.join(", ")
                )
                .into_owned()
            })
    }
}

/// A search of the catalogue. The criteria given must all hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchRequest {
    /// Words to find anywhere: in the record or in the text.
    pub text: String,
    /// Words of the title.
    pub title: String,
    /// Words of the name of an author.
    pub author: String,
    /// The kind of document.
    pub kind: Option<DocumentKind>,
    /// Years of publication, inclusive.
    pub years: Option<(u16, u16)>,
    /// A CQL query to send as it is, instead of the criteria above.
    pub cql: Option<String>,
    /// Position of the first result, from 1.
    pub start: u32,
    /// Number of results, [`MAX_LIMIT`] at most.
    pub limit: u32,
}

impl Default for SearchRequest {
    fn default() -> Self {
        SearchRequest {
            text: String::new(),
            title: String::new(),
            author: String::new(),
            kind: None,
            years: None,
            cql: None,
            start: 1,
            limit: DEFAULT_LIMIT,
        }
    }
}

impl SearchRequest {
    /// A search of these words anywhere.
    pub fn text(text: impl Into<String>) -> SearchRequest {
        SearchRequest {
            text: text.into(),
            ..Default::default()
        }
    }

    /// The same search from another position: the next page.
    pub fn from(mut self, start: u32) -> SearchRequest {
        self.start = start;
        self
    }

    /// The CQL query, or what is wrong with the request.
    pub fn cql(&self) -> Result<String, String> {
        if let Some(cql) = self.cql.as_deref().map(str::trim)
            && !cql.is_empty()
        {
            return Ok(cql.to_string());
        }
        let mut terms = Vec::new();
        let words = |index: &str, value: &str| {
            let value = value.trim();
            (!value.is_empty()).then(|| Cql::term(index, Relation::All, value))
        };
        terms.extend(words("gallica", &self.text));
        terms.extend(words("dc.title", &self.title));
        terms.extend(words("dc.creator", &self.author));
        if let Some(kind) = self.kind {
            terms.push(Cql::term("dc.type", Relation::All, kind.dc_type()));
        }
        if let Some((a, b)) = self.years {
            let (from, to) = if a <= b { (a, b) } else { (b, a) };
            terms.push(Cql::term(
                "gallicapublication_date",
                Relation::Ge,
                &format!("{from:04}/01/01"),
            ));
            terms.push(Cql::term(
                "gallicapublication_date",
                Relation::Le,
                &format!("{to:04}/12/31"),
            ));
        }
        terms
            .into_iter()
            .reduce(Cql::and)
            .map(|cql| cql.to_string())
            .ok_or_else(|| {
                t!("Nothing to search: give words, a title, an author, a kind or years")
                    .into_owned()
            })
    }

    /// The request for the SDK.
    pub fn query(&self) -> Result<sru::SearchQuery, String> {
        Ok(sru::SearchQuery::new(self.cql()?)
            .start_record(self.start)
            .maximum_records(self.limit))
    }
}

/// The criteria of a catalogue search as a front end lets the user type
/// them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchForm {
    /// Words to find anywhere.
    pub text: String,
    /// Words of the title.
    pub title: String,
    /// Words of the name of an author.
    pub author: String,
    /// The kind of document, or any.
    pub kind: Option<DocumentKind>,
    /// Years of publication, as `1921`, `1921-1925` or nothing.
    pub years: String,
}

impl SearchForm {
    /// The search of the first page, or what is wrong with the form.
    pub fn request(&self) -> Result<SearchRequest, String> {
        let request = SearchRequest {
            text: self.text.trim().to_string(),
            title: self.title.trim().to_string(),
            author: self.author.trim().to_string(),
            kind: self.kind,
            years: format::parse_years(&self.years)?,
            ..SearchRequest::default()
        };
        request.cql()?;
        Ok(request)
    }
}

/// One page of results of a catalogue search.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SearchPage {
    /// The CQL query that was sent.
    pub cql: String,
    /// Number of results in all.
    pub total: u32,
    /// Position of the first result of this page, from 1.
    pub start: u32,
    /// Position to ask for the next page, when there is one.
    pub next: Option<u32>,
    /// The results of this page.
    pub hits: Vec<SearchHit>,
    /// What the server had to say about the query.
    pub diagnostics: Vec<String>,
}

impl SearchPage {
    /// Reads the answer of the SDK to `query`.
    pub fn new(query: &sru::SearchQuery, results: SearchResults) -> SearchPage {
        let end = query.start_record + results.records.len() as u32;
        // The server counts from the page it thinks it gave: its word is
        // taken only when it moves forward.
        let next = results
            .next_record_position
            .filter(|next| *next > query.start_record)
            .unwrap_or(end);
        SearchPage {
            cql: query.cql.clone(),
            total: results.number_of_records,
            start: query.start_record,
            next: (!results.records.is_empty() && next <= results.number_of_records)
                .then_some(next),
            hits: results.records.iter().map(SearchHit::new).collect(),
            diagnostics: results.diagnostics,
        }
    }
}

impl SearchPage {
    /// The positions of the first and of the last result of this page.
    pub fn range(&self) -> Option<(u32, u32)> {
        let count = u32::try_from(self.hits.len()).ok()?;
        (count > 0).then(|| (self.start, self.start + count - 1))
    }
}

/// One result of a catalogue search.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SearchHit {
    /// What to resolve and download: a periodical or a document.
    pub ark: Option<Ark>,
    /// Title.
    pub title: Option<String>,
    /// Authors.
    pub authors: Vec<String>,
    /// Date, as the record gives it.
    pub date: Option<String>,
    /// Publisher.
    pub publisher: Option<String>,
    /// Document type (`monographie`, `fascicule`...).
    pub typedoc: Option<String>,
    /// Languages.
    pub languages: Vec<String>,
    /// Number of views, when the record says.
    pub views: Option<u32>,
    /// Address of a small image.
    pub thumbnail: Option<String>,
}

impl SearchHit {
    fn new(record: &SearchRecord) -> SearchHit {
        let dc = &record.dc;
        SearchHit {
            ark: record.ark(),
            title: dc.title().map(str::to_string),
            authors: dc.creators.clone(),
            date: dc.date().map(str::to_string),
            publisher: dc.publishers.first().cloned(),
            typedoc: record.typedoc.clone().or_else(|| dc.types.first().cloned()),
            languages: dc.languages.clone(),
            views: dc.view_count(),
            thumbnail: record.thumbnail.clone(),
        }
    }
}

impl SearchHit {
    /// What to give as a target to download this result.
    pub fn target(&self) -> Option<String> {
        self.ark.as_ref().map(|ark| ark.gallica_url().to_string())
    }
}

/// A search in the text of one document.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextSearchRequest {
    /// URL or ARK of the document: a book or one issue, not a periodical.
    pub target: String,
    /// The words.
    pub query: String,
    /// A view number: its matches come with the place of each word on the
    /// image. Without it, every page that matches comes with an excerpt.
    pub view: Option<u32>,
}

/// The matches of a search in the text of a document.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextMatches {
    /// The document.
    pub ark: Option<Ark>,
    /// The words searched.
    pub query: String,
    /// The view searched, if one was given.
    pub view: Option<u32>,
    /// Number of pages that match, or of words on the view.
    pub count: u32,
    /// The matches.
    pub matches: Vec<ContentMatch>,
}

impl TextMatches {
    /// Reads the answer of the SDK.
    pub fn new(ark: Ark, request: &TextSearchRequest, results: ContentSearchResults) -> Self {
        TextMatches {
            ark: Some(ark),
            query: request.query.trim().to_string(),
            view: request.view,
            count: results.count,
            matches: results.items,
        }
    }
}

/// Where a search is.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Lookup<T> {
    /// Nothing was asked.
    #[default]
    Idle,
    /// The answer is on its way.
    Running,
    /// The answer.
    Done(T),
    /// There will be no answer.
    Failed(Failure),
}

impl<T> Lookup<T> {
    /// `true` while the answer is awaited.
    pub fn is_running(&self) -> bool {
        matches!(self, Lookup::Running)
    }

    /// The answer, if it came.
    pub fn done(&self) -> Option<&T> {
        match self {
            Lookup::Done(answer) => Some(answer),
            _ => None,
        }
    }
}

/// The searches of the application.
#[derive(Debug, Clone, Default)]
pub struct Searches {
    /// The latest catalogue search asked.
    pub request: Option<SearchRequest>,
    /// Its answer.
    pub catalogue: Lookup<SearchPage>,
    /// The latest search asked in the text of a document.
    pub text_request: Option<TextSearchRequest>,
    /// Its answer.
    pub text: Lookup<TextMatches>,
}

impl Searches {
    /// The search of the page after the one shown, if there is one.
    pub fn next_page(&self) -> Option<SearchRequest> {
        let next = self.catalogue.done()?.next?;
        Some(self.request.clone()?.from(next))
    }

    /// The search of the page before the one shown, if there is one.
    pub fn previous_page(&self) -> Option<SearchRequest> {
        let page = self.catalogue.done()?;
        let request = self.request.clone()?;
        let start = page.start.saturating_sub(request.limit.max(1)).max(1);
        (page.start > 1).then(|| request.from(start))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_cql() {
        let mut request = SearchRequest::text(" belles images ");
        assert_eq!(request.cql().unwrap(), r#"(gallica all "belles images")"#);
        request.title = "figaro".into();
        request.author = "Hugo, Victor".into();
        request.kind = Some(DocumentKind::Periodical);
        request.years = Some((1925, 1921));
        assert_eq!(
            request.cql().unwrap(),
            r#"(gallica all "belles images") and (dc.title all "figaro") and (dc.creator all "Hugo, Victor") and (dc.type all "fascicule") and (gallicapublication_date >= "1921/01/01") and (gallicapublication_date <= "1925/12/31")"#
        );
        // Quotes cannot end the term.
        let quoted = SearchRequest::text(r#"a" or (dc.type all "x"#);
        assert_eq!(
            quoted.cql().unwrap(),
            r#"(gallica all "a\" or (dc.type all \"x")"#
        );
        // A query in CQL goes as it is.
        request.cql = Some(" dc.title adj \"le figaro\" ".into());
        assert_eq!(request.cql().unwrap(), r#"dc.title adj "le figaro""#);
        assert!(SearchRequest::default().cql().is_err());
        assert!(SearchRequest::text("   ").cql().is_err());
    }

    #[test]
    fn pages() {
        let query = SearchRequest::text("x").from(0).query().unwrap();
        assert_eq!((query.start_record, query.maximum_records), (1, 20));
        let mut request = SearchRequest::text("x").from(41);
        request.limit = 500;
        let query = request.query().unwrap();
        assert_eq!((query.start_record, query.maximum_records), (41, 50));

        let results = |records: usize, total: u32, next: Option<u32>| {
            let mut results = SearchResults::default();
            results.records = vec![SearchRecord::default(); records];
            results.number_of_records = total;
            results.next_record_position = next;
            results
        };
        // The server says where the next page starts, or the count does.
        assert_eq!(
            SearchPage::new(&query, results(50, 567, Some(91))).next,
            Some(91)
        );
        assert_eq!(
            SearchPage::new(&query, results(50, 567, None)).next,
            Some(91)
        );
        // The last page, and a page past the end.
        assert_eq!(SearchPage::new(&query, results(50, 90, None)).next, None);
        assert_eq!(SearchPage::new(&query, results(0, 30, None)).next, None);
    }

    #[test]
    fn reads_a_form() {
        let mut form = SearchForm {
            title: " figaro ".into(),
            years: "1925-1921".into(),
            ..SearchForm::default()
        };
        let request = form.request().unwrap();
        assert_eq!(request.title, "figaro");
        assert_eq!(request.years, Some((1921, 1925)));
        assert_eq!((request.start, request.limit), (1, DEFAULT_LIMIT));
        form.years = "long ago".into();
        assert!(form.request().is_err());
        assert!(SearchForm::default().request().is_err());
    }

    #[test]
    fn turns_pages() {
        let mut searches = Searches::default();
        assert_eq!(searches.next_page(), None);
        assert_eq!(searches.previous_page(), None);
        let request = SearchRequest::text("x");
        let page = |start: u32, next: Option<u32>| SearchPage {
            start,
            next,
            total: 45,
            hits: vec![SearchHit::default(); 20],
            ..SearchPage::default()
        };
        searches.request = Some(request.clone());
        searches.catalogue = Lookup::Done(page(1, Some(21)));
        assert_eq!(searches.next_page(), Some(request.clone().from(21)));
        assert_eq!(searches.previous_page(), None);
        assert_eq!(page(1, Some(21)).range(), Some((1, 20)));

        searches.request = Some(request.clone().from(41));
        searches.catalogue = Lookup::Done(page(41, None));
        assert_eq!(searches.next_page(), None);
        assert_eq!(searches.previous_page(), Some(request.clone().from(21)));
        // A page that does not start on a multiple of the size.
        searches.request = Some(request.clone().from(5));
        searches.catalogue = Lookup::Done(page(5, Some(25)));
        assert_eq!(searches.previous_page(), Some(request.from(1)));
        assert_eq!(SearchPage::default().range(), None);
    }

    #[test]
    fn cycles_kinds() {
        let mut kind = None;
        let mut seen = vec![];
        for _ in 0..=DocumentKind::ALL.len() {
            kind = DocumentKind::cycle(kind, true);
            seen.push(kind);
        }
        assert_eq!(seen.first(), Some(&Some(DocumentKind::Book)));
        assert_eq!(seen.last(), Some(&None));
        assert_eq!(DocumentKind::cycle(None, false), Some(DocumentKind::Video));
        assert_eq!(DocumentKind::cycle(Some(DocumentKind::Book), false), None);
    }

    #[test]
    fn reads_kinds() {
        for kind in DocumentKind::ALL {
            assert_eq!(kind.to_string().parse::<DocumentKind>().unwrap(), kind);
            assert_eq!(kind.dc_type().parse::<DocumentKind>().unwrap(), kind);
        }
        assert_eq!(" Map ".parse::<DocumentKind>().unwrap(), DocumentKind::Map);
        assert!(
            "novel"
                .parse::<DocumentKind>()
                .unwrap_err()
                .contains("book")
        );
    }
}
