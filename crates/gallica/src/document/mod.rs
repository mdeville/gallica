//! The Gallica document services: `Issues`, `OAIRecord`, `Pagination`,
//! `ContentSearch`, `Toc`, plain text, ALTO OCR, PDF and preview images.
//!
//! See <https://api.bnf.fr/fr/metadonnees-et-structure-des-documents-gallica>
//! and <https://api.bnf.fr/fr/rechercher-et-recuperer-le-texte-des-documents-gallica>.

mod html;
mod issues;
mod pagination;
mod record;
mod search;
mod toc;

use bytes::Bytes;
use url::Url;

use crate::ark::Ark;
use crate::client::{Client, endpoint};
use crate::download::{DownloadOptions, DownloadOutcome};
use crate::error::Result;
use crate::quota::QuotaClass;

pub use issues::{Date, Issue, IssueList, IssueYears, parse_issue_list, parse_issue_years};
pub use pagination::{Page, Pagination, parse_pagination};
pub use record::{MediaTrack, OaiRecord, parse_oai_record};
pub use search::{ContentMatch, ContentSearchResults, WordBox, parse_content_search};
pub use toc::{Toc, TocEntry, TocFormat, parse_toc};

/// Preview image sizes served by Gallica outside IIIF.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PreviewSize {
    /// One side is 128 or 192 px.
    Thumbnail,
    /// One side is 256 or 384 px.
    LowRes,
    /// One side is 512 or 768 px.
    MedRes,
    /// One side is 1024 or 1536 px.
    HighRes,
}

impl PreviewSize {
    /// The quota class: the same for every size.
    pub fn quota_class(self) -> QuotaClass {
        QuotaClass::Preview
    }

    /// The qualifier used in URLs.
    pub fn qualifier(self) -> &'static str {
        match self {
            PreviewSize::Thumbnail => "thumbnail",
            PreviewSize::LowRes => "lowres",
            PreviewSize::MedRes => "medres",
            PreviewSize::HighRes => "highres",
        }
    }
}

impl Client {
    /// Lists the years for which a periodical has issues online.
    pub async fn issue_years(&self, periodical: &Ark) -> Result<IssueYears> {
        let url = self.service_url(endpoint::ISSUES, &[("ark", &periodical.issues_id())])?;
        let xml = self.get_text(url).await?;
        parse_issue_years(&xml)
    }

    /// Lists the issues of a periodical for one year.
    pub async fn issues(&self, periodical: &Ark, year: u16) -> Result<IssueList> {
        let url = self.service_url(
            endpoint::ISSUES,
            &[
                ("ark", &periodical.issues_id()),
                ("date", &year.to_string()),
            ],
        )?;
        let xml = self.get_text(url).await?;
        parse_issue_list(&xml, year)
    }

    /// Fetches the bibliographic record of a document.
    pub async fn oai_record(&self, ark: &Ark) -> Result<OaiRecord> {
        let url = self.service_url(endpoint::OAI_RECORD, &[("ark", &ark.id())])?;
        let xml = self.get_text(url).await?;
        parse_oai_record(&xml)
    }

    /// Fetches the page structure of a document.
    pub async fn pagination(&self, ark: &Ark) -> Result<Pagination> {
        let url = self.service_url(endpoint::PAGINATION, &[("ark", &ark.id())])?;
        let xml = self.get_text(url).await?;
        parse_pagination(&xml)
    }

    /// Searches the full text of a document. Without `page`, returns every
    /// page that matches, with an excerpt. With `page`, returns the word
    /// boxes on that view. The two are separate services on the gateway.
    pub async fn content_search(
        &self,
        ark: &Ark,
        query: &str,
        page: Option<u32>,
    ) -> Result<ContentSearchResults> {
        let id = ark.id();
        let page_s;
        let mut params: Vec<(&str, &str)> = vec![("ark", &id), ("query", query)];
        let service = match page {
            Some(p) => {
                page_s = p.to_string();
                params.push(("page", &page_s));
                endpoint::CONTENT_SEARCH_POSITIONS
            }
            None => endpoint::CONTENT_SEARCH_OCCURRENCES,
        };
        let url = self.service_url(service, &params)?;
        let xml = self.get_text(url).await?;
        parse_content_search(&xml)
    }

    /// Fetches the table of contents of a document.
    pub async fn toc(&self, ark: &Ark) -> Result<Toc> {
        let url = self.service_url(endpoint::TOC, &[("ark", &ark.id())])?;
        let body = self.get_text(url).await?;
        Ok(parse_toc(body))
    }

    /// URL of the plain text (`texteBrut`) of a document, optionally limited
    /// to `count` views starting at view `from`.
    pub fn text_url(&self, ark: &Ark, range: Option<(u32, u32)>) -> Result<Url> {
        let text = endpoint::TEXT;
        match range {
            Some((from, 1)) => self.url(&format!("{text}/{}/f{from}.texteBrut", ark.id())),
            Some((from, count)) => {
                self.url(&format!("{text}/{}/f{from}n{count}.texteBrut", ark.id()))
            }
            None => self.url(&format!("{text}/{}.texteBrut", ark.id())),
        }
    }

    /// Fetches the plain text of a document, optionally limited to a range
    /// of views `(from, count)`.
    ///
    /// The BnF deprecates the whole document form (`None`) and allows it 6
    /// times per minute, against 20 for a view. Only the whole document and
    /// the single view (`count` of 1) forms are documented.
    pub async fn text(&self, ark: &Ark, range: Option<(u32, u32)>) -> Result<String> {
        let class = match range {
            Some(_) => QuotaClass::ViewText,
            None => QuotaClass::DocumentText,
        };
        self.get_text_classed(self.text_url(ark, range)?, class)
            .await
    }

    /// URL of the ALTO OCR of one view.
    pub fn alto_url(&self, ark: &Ark, view: u32) -> Result<Url> {
        let mut url = self.url(endpoint::ALTO)?;
        url.query_pairs_mut()
            .append_pair("O", ark.name())
            .append_pair("E", "ALTO")
            .append_pair("Deb", &view.to_string());
        Ok(url)
    }

    /// Fetches the ALTO OCR XML of one view.
    pub async fn alto(&self, ark: &Ark, view: u32) -> Result<String> {
        self.get_text_classed(self.alto_url(ark, view)?, QuotaClass::Alto)
            .await
    }

    /// URL of the PDF of a document, optionally limited to `count` views
    /// starting at view `from`.
    ///
    /// The gateway has no PDF export: this is the `gallica.bnf.fr` address,
    /// which the BnF may retire and which sits behind a bot challenge.
    pub fn pdf_url(&self, ark: &Ark, range: Option<(u32, u32)>) -> Result<Url> {
        match range {
            Some((from, count)) => self.legacy_url(&format!("{}/f{from}n{count}.pdf", ark.id())),
            None => self.legacy_url(&format!("{}.pdf", ark.id())),
        }
    }

    /// Fetches the PDF of a document into memory. Prefer
    /// [`Client::download_pdf`] for large documents. See
    /// [`Client::pdf_url`] for the status of this service.
    pub async fn pdf(&self, ark: &Ark, range: Option<(u32, u32)>) -> Result<Bytes> {
        let _permit = self.download_permit().await;
        self.fetch_bytes(self.pdf_url(ark, range)?, QuotaClass::Pdf, true)
            .await
    }

    /// Downloads the PDF of a document to a file. See [`Client::download`]
    /// for the behaviour of `options` and [`Client::pdf_url`] for the status
    /// of this service.
    pub async fn download_pdf(
        &self,
        ark: &Ark,
        range: Option<(u32, u32)>,
        path: impl AsRef<std::path::Path>,
        options: &DownloadOptions,
    ) -> Result<DownloadOutcome> {
        self.download_classed(self.pdf_url(ark, range)?, path, options, QuotaClass::Pdf)
            .await
    }

    /// URL of a pre-computed preview image of one view.
    pub fn preview_url(&self, ark: &Ark, view: u32, size: PreviewSize) -> Result<Url> {
        self.url(&format!(
            "{}/{}/f{view}.{}",
            endpoint::IMAGE,
            ark.id(),
            size.qualifier()
        ))
    }

    /// Fetches a pre-computed preview image of one view.
    pub async fn preview(&self, ark: &Ark, view: u32, size: PreviewSize) -> Result<Bytes> {
        self.fetch_bytes(self.preview_url(ark, view, size)?, size.quota_class(), true)
            .await
    }
}
