//! The HTTP client shared by every API.
//!
//! [`Client`] wraps a `reqwest` client with the politeness features a bulk
//! downloader needs: a minimum interval between requests, bounded download
//! concurrency, and automatic retries with exponential backoff on transient
//! failures (HTTP 429/5xx, timeouts, connection resets).
//!
//! Requests go to the BnF API gateway, `https://openapi.bnf.fr/`, where each
//! service lives under its own prefix (see [`endpoint`]). Only the PDF export
//! has no counterpart there and is still asked from `https://gallica.bnf.fr/`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use reqwest::header::{ACCEPT, HeaderMap, HeaderValue, RETRY_AFTER, USER_AGENT};
use reqwest::{Response, StatusCode};
use tokio::sync::{Mutex, Semaphore};
use url::Url;

use crate::ark::{GALLICA_API_BASE_URL, GALLICA_BASE_URL};
use crate::error::{Error, Result};
use crate::quota::{QuotaClass, QuotaSet, QuotaWaitHook, Quotas};

/// Default `User-Agent` sent to Gallica.
pub const DEFAULT_USER_AGENT: &str = concat!(
    "gallica-rs/",
    env!("CARGO_PKG_VERSION"),
    " (Rust client for the Gallica APIs)"
);

/// Paths of the Gallica services on the gateway, relative to the base URL.
///
/// The `1.0.0` segment is the version of the API product, not of the
/// standard it serves.
pub mod endpoint {
    /// `Issues`: years and issues of a periodical.
    pub const ISSUES: &str = "date/periodique/gallica/1.0.0/Issues";
    /// `OAIRecord`: bibliographic record of a document.
    pub const OAI_RECORD: &str = "document/oaidc/gallica/1.0.0/OAIRecord";
    /// `Pagination`: views of a document.
    pub const PAGINATION: &str = "document/pagination/gallica/1.0.0/Pagination";
    /// `Toc`: table of contents.
    pub const TOC: &str = "document/tdm/gallica/1.0.0/Toc";
    /// `ContentSearch` without a page: the matches in a document. The
    /// spelling is the gateway's.
    pub const CONTENT_SEARCH_OCCURRENCES: &str = "occurence/texte/gallica/1.0.0/ContentSearch";
    /// `ContentSearch` with a page: the word boxes on one view.
    pub const CONTENT_SEARCH_POSITIONS: &str = "position/texte/gallica/1.0.0/ContentSearch";
    /// SRU search.
    pub const SRU: &str = "recherche/sru/gallica/1.0.0/sru";
    /// Prefix of the pre-computed images, followed by `ark:/...`.
    pub const IMAGE: &str = "image/gallica/1.0.0";
    /// Prefix of the plain text exports, followed by `ark:/...`.
    pub const TEXT: &str = "texte/brut/gallica/1.0.0";
    /// ALTO OCR.
    pub const ALTO: &str = "texte/ocr/gallica/1.0.0/RequestDigitalElement";
    /// Prefix of the IIIF Image API 3, followed by `ark:/...`.
    pub const IIIF_IMAGE: &str = "image/iiif/gallica/1.0.0/image/v3";
    /// Prefix of the IIIF Presentation API 3, followed by `ark:/...`.
    pub const IIIF_PRESENTATION: &str = "presentation/iiif/gallica/1.0.0/presentation/v3";
}

/// Retry policy for transient failures.
#[derive(Debug, Clone)]
pub struct RetryPolicy {
    /// Maximum number of attempts (1 = no retry).
    pub max_attempts: u32,
    /// Delay before the first retry; doubled after each failure.
    pub initial_backoff: Duration,
    /// Upper bound for the backoff delay.
    pub max_backoff: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        RetryPolicy {
            max_attempts: 5,
            initial_backoff: Duration::from_secs(1),
            max_backoff: Duration::from_secs(60),
        }
    }
}

impl RetryPolicy {
    /// A policy that never retries.
    pub fn none() -> Self {
        RetryPolicy {
            max_attempts: 1,
            ..Default::default()
        }
    }

    fn backoff_for(&self, attempt: u32) -> Duration {
        let factor = 2u32.saturating_pow(attempt.saturating_sub(1));
        self.initial_backoff
            .saturating_mul(factor)
            .min(self.max_backoff)
    }
}

/// Builder for [`Client`].
#[derive(Clone)]
pub struct ClientBuilder {
    base_url: Url,
    legacy_base_url: Url,
    user_agent: String,
    timeout: Duration,
    connect_timeout: Duration,
    min_request_interval: Duration,
    max_concurrent_downloads: usize,
    retry: RetryPolicy,
    quotas: Quotas,
    on_quota_wait: Option<QuotaWaitHook>,
}

impl std::fmt::Debug for ClientBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientBuilder")
            .field("base_url", &self.base_url.as_str())
            .field("user_agent", &self.user_agent)
            .field("quotas", &self.quotas)
            .finish_non_exhaustive()
    }
}

impl Default for ClientBuilder {
    fn default() -> Self {
        ClientBuilder {
            base_url: Url::parse(GALLICA_API_BASE_URL).expect("constant URL"),
            legacy_base_url: Url::parse(GALLICA_BASE_URL).expect("constant URL"),
            user_agent: DEFAULT_USER_AGENT.to_string(),
            timeout: Duration::from_secs(120),
            connect_timeout: Duration::from_secs(20),
            min_request_interval: Duration::from_millis(400),
            max_concurrent_downloads: 2,
            retry: RetryPolicy::default(),
            quotas: Quotas::default(),
            on_quota_wait: None,
        }
    }
}

impl ClientBuilder {
    /// Creates a builder with default settings.
    pub fn new() -> Self {
        Self::default()
    }

    /// Overrides the base URL of every request (useful for tests and
    /// mirrors): the gateway's, and the one PDF exports are asked from.
    pub fn base_url(mut self, url: impl AsRef<str>) -> Result<Self> {
        let url = parse_base(url.as_ref())?;
        self.legacy_base_url = url.clone();
        self.base_url = url;
        Ok(self)
    }

    /// Overrides only the base URL PDF exports are asked from
    /// (default `https://gallica.bnf.fr/`). Call it after
    /// [`ClientBuilder::base_url`].
    pub fn legacy_base_url(mut self, url: impl AsRef<str>) -> Result<Self> {
        self.legacy_base_url = parse_base(url.as_ref())?;
        Ok(self)
    }

    /// Sets the `User-Agent` header. Gallica asks that automated clients
    /// identify themselves; a contact address in the string is a good idea.
    pub fn user_agent(mut self, ua: impl Into<String>) -> Self {
        self.user_agent = ua.into();
        self
    }

    /// Total timeout for a single request (default 120 s).
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Minimum delay between two requests, across all tasks sharing the
    /// client (default 400 ms, i.e. the 150 requests per minute the gateway
    /// allows in total).
    pub fn min_request_interval(mut self, interval: Duration) -> Self {
        self.min_request_interval = interval;
        self
    }

    /// Maximum number of file downloads in flight at once (default 2).
    pub fn max_concurrent_downloads(mut self, n: usize) -> Self {
        self.max_concurrent_downloads = n.max(1);
        self
    }

    /// Retry policy for transient failures.
    pub fn retry(mut self, retry: RetryPolicy) -> Self {
        self.retry = retry;
        self
    }

    /// Per-endpoint quotas (default: the limits published by the BnF, see
    /// [`Quotas::bnf`]).
    pub fn quotas(mut self, quotas: Quotas) -> Self {
        self.quotas = quotas;
        self
    }

    /// Called whenever a request has to wait for a quota, with the class and
    /// the duration of the wait. Useful to show the wait in a UI.
    pub fn on_quota_wait(
        mut self,
        f: impl Fn(QuotaClass, Duration) + Send + Sync + 'static,
    ) -> Self {
        self.on_quota_wait = Some(std::sync::Arc::new(f));
        self
    }

    /// Builds the client.
    pub fn build(self) -> Result<Client> {
        let mut headers = HeaderMap::new();
        headers.insert(
            USER_AGENT,
            HeaderValue::from_str(&self.user_agent)
                .map_err(|e| Error::InvalidArgument(format!("user agent: {e}")))?,
        );
        let http = reqwest::Client::builder()
            .default_headers(headers)
            .timeout(self.timeout)
            .connect_timeout(self.connect_timeout)
            .gzip(true)
            .build()?;
        Ok(Client {
            inner: Arc::new(Inner {
                http,
                base_url: self.base_url,
                legacy_base_url: self.legacy_base_url,
                retry: self.retry,
                throttle: Throttle::new(self.min_request_interval),
                download_permits: Semaphore::new(self.max_concurrent_downloads),
                quotas: QuotaSet::new(&self.quotas, self.on_quota_wait),
            }),
        })
    }
}

/// A Gallica API client. Cheap to clone; clones share connections, the
/// request throttle and the download concurrency limit.
#[derive(Clone)]
pub struct Client {
    inner: Arc<Inner>,
}

struct Inner {
    http: reqwest::Client,
    base_url: Url,
    legacy_base_url: Url,
    retry: RetryPolicy,
    throttle: Throttle,
    download_permits: Semaphore,
    quotas: QuotaSet,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client")
            .field("base_url", &self.inner.base_url.as_str())
            .finish_non_exhaustive()
    }
}

impl Default for Client {
    fn default() -> Self {
        Self::new()
    }
}

impl Client {
    /// Creates a client with default settings.
    pub fn new() -> Client {
        ClientBuilder::default()
            .build()
            .expect("default client configuration is valid")
    }

    /// Returns a builder to customise the client.
    pub fn builder() -> ClientBuilder {
        ClientBuilder::default()
    }

    /// The base URL requests are made against.
    pub fn base_url(&self) -> &Url {
        &self.inner.base_url
    }

    /// Builds a URL relative to the base URL.
    ///
    /// Gallica paths contain `ark:/`, which `Url::join` would read as a
    /// scheme, so the path is appended by hand.
    pub fn url(&self, path: &str) -> Result<Url> {
        Ok(append(&self.inner.base_url, path))
    }

    /// Builds a URL on `gallica.bnf.fr`, for what the gateway does not serve.
    pub fn legacy_url(&self, path: &str) -> Result<Url> {
        Ok(append(&self.inner.legacy_base_url, path))
    }

    /// Builds the URL of a service (see [`endpoint`]) with query parameters.
    pub fn service_url(&self, endpoint: &str, params: &[(&str, &str)]) -> Result<Url> {
        let mut url = self.url(endpoint)?;
        {
            let mut q = url.query_pairs_mut();
            for (k, v) in params {
                q.append_pair(k, v);
            }
        }
        Ok(url)
    }

    /// Performs a GET request with throttling and retries, returning the
    /// response once a success status has been received.
    pub async fn get(&self, url: Url) -> Result<Response> {
        self.request(url, QuotaClass::Default, None).await
    }

    /// Like [`Client::get`], also counting the request against the quota of
    /// the given class.
    pub async fn get_classed(&self, url: Url, class: QuotaClass) -> Result<Response> {
        self.request(url, class, None).await
    }

    pub(crate) async fn request(
        &self,
        url: Url,
        class: QuotaClass,
        accept: Option<&str>,
    ) -> Result<Response> {
        let policy = &self.inner.retry;
        let mut attempt = 0u32;
        loop {
            attempt += 1;
            self.inner.quotas.acquire(class).await;
            self.inner.throttle.wait().await;
            tracing::debug!(%url, attempt, "GET");
            let mut req = self.inner.http.get(url.clone());
            if let Some(a) = accept {
                req = req.header(ACCEPT, a);
            }
            let outcome = match req.send().await {
                Ok(resp) => check_status(resp).await,
                Err(e) => Err((Error::Transport(e), None)),
            };
            match outcome {
                Ok(resp) => return Ok(resp),
                Err((err, retry_after)) => {
                    if !err.is_retryable() || attempt >= policy.max_attempts {
                        if attempt > 1 {
                            return Err(Error::RetriesExhausted {
                                url: url.to_string(),
                                attempts: attempt,
                                last: Box::new(err),
                            });
                        }
                        return Err(err);
                    }
                    let delay = retry_after.unwrap_or_else(|| policy.backoff_for(attempt));
                    tracing::warn!(%url, attempt, ?delay, error = %err, "retrying");
                    tokio::time::sleep(delay).await;
                }
            }
        }
    }

    /// GET and return the body as text.
    pub async fn get_text(&self, url: Url) -> Result<String> {
        self.get_text_classed(url, QuotaClass::Default).await
    }

    /// Like [`Client::get_text`], counting the request against the quota of
    /// the given class.
    pub async fn get_text_classed(&self, url: Url, class: QuotaClass) -> Result<String> {
        Ok(self.request(url, class, None).await?.text().await?)
    }

    /// GET and return the body as bytes.
    pub async fn get_bytes(&self, url: Url) -> Result<Bytes> {
        Ok(self.get(url).await?.bytes().await?)
    }

    /// GET and deserialise the body as JSON.
    pub async fn get_json<T: serde::de::DeserializeOwned>(&self, url: Url) -> Result<T> {
        self.get_json_classed(url, QuotaClass::Default).await
    }

    /// Like [`Client::get_json`], counting the request against the quota of
    /// the given class.
    pub async fn get_json_classed<T: serde::de::DeserializeOwned>(
        &self,
        url: Url,
        class: QuotaClass,
    ) -> Result<T> {
        let text = self
            .request(url, class, Some("application/json, application/ld+json"))
            .await?
            .text()
            .await?;
        Ok(serde_json::from_str(&text)?)
    }

    /// Reads a whole body into memory, paced by the transfer volume of the
    /// class, if it has one.
    pub(crate) async fn read_body(&self, resp: Response, class: QuotaClass) -> Result<Bytes> {
        use futures::StreamExt;
        let mut out = bytes::BytesMut::with_capacity(resp.content_length().unwrap_or(0) as usize);
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk?;
            if let Some(b) = self.inner.quotas.bandwidth(class) {
                b.consume(chunk.len()).await;
            }
            out.extend_from_slice(&chunk);
        }
        Ok(out.freeze())
    }

    pub(crate) fn bandwidth_limiter(
        &self,
        class: QuotaClass,
    ) -> Option<&crate::quota::BandwidthLimiter> {
        self.inner.quotas.bandwidth(class)
    }

    /// Acquires a download slot; dropped when the download finishes.
    pub(crate) async fn download_permit(&self) -> tokio::sync::SemaphorePermit<'_> {
        self.inner
            .download_permits
            .acquire()
            .await
            .expect("semaphore is never closed")
    }
}

fn parse_base(url: &str) -> Result<Url> {
    let mut url = Url::parse(url)?;
    if !url.path().ends_with('/') {
        let p = format!("{}/", url.path());
        url.set_path(&p);
    }
    Ok(url)
}

fn append(base: &Url, path: &str) -> Url {
    let mut url = base.clone();
    let joined = format!("{}{}", url.path(), path.trim_start_matches('/'));
    url.set_path(&joined);
    url
}

/// Turns a response into an error unless the status is a success.
async fn check_status(resp: Response) -> std::result::Result<Response, (Error, Option<Duration>)> {
    let status = resp.status();
    if status.is_success() {
        return Ok(resp);
    }
    let url = resp.url().to_string();
    let retry_after = resp
        .headers()
        .get(RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .map(Duration::from_secs);
    let is_text = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|ct| ct.starts_with("text/") || ct.contains("json") || ct.contains("xml"))
        .unwrap_or(false);
    let body = if is_text {
        resp.text().await.ok().map(|t| snippet(&t))
    } else {
        None
    };
    let err = if status == StatusCode::NOT_FOUND {
        Error::NotFound(url)
    } else {
        Error::Http {
            url,
            status: status.as_u16(),
            body,
        }
    };
    Err((err, retry_after))
}

fn snippet(text: &str) -> String {
    // Strip tags so HTML error pages stay readable.
    let mut out = String::new();
    let mut in_tag = false;
    for c in text.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    let collapsed: String = out.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.chars().take(200).collect()
}

/// Enforces a minimum interval between requests across tasks.
struct Throttle {
    interval: Duration,
    next_allowed: Mutex<Instant>,
}

impl Throttle {
    fn new(interval: Duration) -> Self {
        Throttle {
            interval,
            next_allowed: Mutex::new(Instant::now()),
        }
    }

    async fn wait(&self) {
        if self.interval.is_zero() {
            return;
        }
        let mut next = self.next_allowed.lock().await;
        let now = Instant::now();
        if *next > now {
            tokio::time::sleep(*next - now).await;
        }
        *next = Instant::now() + self.interval;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ark_paths_stay_relative() {
        let c = Client::new();
        assert_eq!(
            c.legacy_url("ark:/12148/bpt6k5619759j.pdf")
                .unwrap()
                .as_str(),
            "https://gallica.bnf.fr/ark:/12148/bpt6k5619759j.pdf"
        );
        assert_eq!(
            c.url(endpoint::SRU).unwrap().as_str(),
            "https://openapi.bnf.fr/recherche/sru/gallica/1.0.0/sru"
        );
        assert_eq!(
            c.service_url(endpoint::ISSUES, &[("ark", "ark:/12148/cb1/date")])
                .unwrap()
                .as_str(),
            "https://openapi.bnf.fr/date/periodique/gallica/1.0.0/Issues?ark=ark%3A%2F12148%2Fcb1%2Fdate"
        );
        let c = Client::builder()
            .base_url("http://127.0.0.1:1234/prefix")
            .unwrap()
            .build()
            .unwrap();
        assert_eq!(
            c.url("texte/brut/gallica/1.0.0/ark:/12148/x/f1.texteBrut")
                .unwrap()
                .as_str(),
            "http://127.0.0.1:1234/prefix/texte/brut/gallica/1.0.0/ark:/12148/x/f1.texteBrut"
        );
        assert_eq!(
            c.legacy_url("ark:/12148/x.pdf").unwrap().as_str(),
            "http://127.0.0.1:1234/prefix/ark:/12148/x.pdf"
        );
    }
}
