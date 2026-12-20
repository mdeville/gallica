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
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderValue, RETRY_AFTER, USER_AGENT};
use reqwest::{Response, StatusCode};
use tokio::sync::Semaphore;
use url::Url;

use crate::ark::{GALLICA_API_BASE_URL, GALLICA_BASE_URL};
use crate::error::{Error, Result};
use crate::quota::{Pacer, QuotaClass, QuotaWaitHook, Quotas};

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
    /// Delay before the first retry; doubled after each failure. Up to a
    /// quarter is added at random, so that clients do not retry in step.
    pub initial_backoff: Duration,
    /// Upper bound for the backoff delay.
    pub max_backoff: Duration,
    /// The longest `Retry-After` waited out. Beyond it the request fails with
    /// [`Error::RetryLater`]: it is never retried sooner than asked.
    pub max_retry_after: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        RetryPolicy {
            max_attempts: 5,
            initial_backoff: Duration::from_secs(1),
            max_backoff: Duration::from_secs(60),
            max_retry_after: Duration::from_secs(15 * 60),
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
        let delay = self
            .initial_backoff
            .saturating_mul(factor)
            .min(self.max_backoff);
        delay.mul_f64(1.0 + fastrand::f64() / 4.0)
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
        let pacer = Pacer::new(&self.quotas, self.min_request_interval, self.on_quota_wait);
        Ok(Client {
            http: http_client(&self.user_agent, self.timeout, self.connect_timeout)?,
            inner: Arc::new(Inner {
                timeout: self.timeout,
                connect_timeout: self.connect_timeout,
                base_url: self.base_url,
                legacy_base_url: self.legacy_base_url,
                retry: self.retry,
                download_permits: Semaphore::new(self.max_concurrent_downloads),
                pacer,
            }),
        })
    }
}

fn http_client(
    user_agent: &str,
    timeout: Duration,
    connect_timeout: Duration,
) -> Result<reqwest::Client> {
    let mut headers = HeaderMap::new();
    headers.insert(
        USER_AGENT,
        HeaderValue::from_str(user_agent)
            .map_err(|e| Error::InvalidArgument(format!("user agent: {e}")))?,
    );
    Ok(reqwest::Client::builder()
        .default_headers(headers)
        .timeout(timeout)
        .connect_timeout(connect_timeout)
        .gzip(true)
        .tls_backend_preconfigured(tls()?)
        .build()?)
}

/// TLS as the client speaks it: the root certificates of Mozilla, carried in
/// the program, so that it works the same on a system that has none or other
/// ones.
fn tls() -> Result<rustls::ClientConfig> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    // Also for the process, where there is none yet: reqwest is built without
    // a provider, and another client of the program (the tests have one) would
    // panic for lack of it.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let provider = std::sync::Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| Error::InvalidArgument(format!("TLS: {e}")))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    // reqwest leaves this to who configures TLS.
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(config)
}

/// A Gallica API client. Cheap to clone; clones share connections, the
/// request throttle and the download concurrency limit.
#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    inner: Arc<Inner>,
}

struct Inner {
    timeout: Duration,
    connect_timeout: Duration,
    base_url: Url,
    legacy_base_url: Url,
    retry: RetryPolicy,
    download_permits: Semaphore,
    pacer: Pacer,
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

    /// This client with another `User-Agent`. The two share the request
    /// throttle, the download limit and the quotas already used.
    pub fn with_user_agent(&self, user_agent: &str) -> Result<Client> {
        Ok(Client {
            http: http_client(user_agent, self.inner.timeout, self.inner.connect_timeout)?,
            inner: self.inner.clone(),
        })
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
        let mut retry = self.retries(&url, class);
        loop {
            match self.send(&url, class, accept).await {
                Ok(resp) => return Ok(resp),
                Err(e) => retry.after(e).await?,
            }
        }
    }

    /// Sends one request, without retrying.
    pub(crate) async fn send(
        &self,
        url: &Url,
        class: QuotaClass,
        accept: Option<&str>,
    ) -> std::result::Result<Response, Failure> {
        self.inner.pacer.acquire(class).await;
        tracing::debug!(%url, "GET");
        let mut req = self.http.get(url.clone());
        if let Some(a) = accept {
            req = req.header(ACCEPT, a);
        }
        check_status(req.send().await.map_err(Error::from)?).await
    }

    /// Follows the attempts at one request. The body is part of the attempt:
    /// a connection that drops while it is read deserves another try too.
    pub(crate) fn retries<'a>(&'a self, url: &'a Url, class: QuotaClass) -> Retries<'a> {
        Retries {
            client: self,
            url,
            class,
            attempt: 1,
        }
    }

    async fn fetch_text(
        &self,
        url: Url,
        class: QuotaClass,
        accept: Option<&str>,
    ) -> Result<String> {
        let mut retry = self.retries(&url, class);
        loop {
            let attempt = async {
                let resp = self.send(&url, class, accept).await?;
                Ok::<_, Failure>(resp.text().await.map_err(Error::from)?)
            };
            match attempt.await {
                Ok(body) => return Ok(body),
                Err(e) => retry.after(e).await?,
            }
        }
    }

    /// GET and return the body as bytes, paced by the transfer volume of the
    /// class, if it has one. With `reject_html`, an HTML page is an error: it
    /// stands for a file the server does not want to give.
    pub(crate) async fn fetch_bytes(
        &self,
        url: Url,
        class: QuotaClass,
        reject_html: bool,
    ) -> Result<Bytes> {
        let mut retry = self.retries(&url, class);
        loop {
            let attempt = async {
                let resp = self.send(&url, class, None).await?;
                if reject_html {
                    check_not_html(&resp, &url)?;
                }
                Ok::<_, Failure>(self.read_body(resp, class).await?)
            };
            match attempt.await {
                Ok(body) => return Ok(body),
                Err(e) => retry.after(e).await?,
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
        self.fetch_text(url, class, None).await
    }

    /// GET and return the body as bytes.
    pub async fn get_bytes(&self, url: Url) -> Result<Bytes> {
        self.fetch_bytes(url, QuotaClass::Default, false).await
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
            .fetch_text(url, class, Some("application/json, application/ld+json"))
            .await?;
        Ok(serde_json::from_str(&text)?)
    }

    /// Reads a whole body into memory, paced by the transfer volume of the
    /// class, if it has one.
    async fn read_body(&self, resp: Response, class: QuotaClass) -> Result<Bytes> {
        use futures::StreamExt;
        let mut out = bytes::BytesMut::with_capacity(resp.content_length().unwrap_or(0) as usize);
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk?;
            if let Some(b) = self.inner.pacer.bandwidth(class) {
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
        self.inner.pacer.bandwidth(class)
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
async fn check_status(resp: Response) -> std::result::Result<Response, Failure> {
    let status = resp.status();
    if status.is_success() {
        return Ok(resp);
    }
    let url = resp.url().to_string();
    let retry_after = resp
        .headers()
        .get(RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| parse_retry_after(s, SystemTime::now()));
    let is_text = resp
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|ct| ct.starts_with("text/") || ct.contains("json") || ct.contains("xml"))
        .unwrap_or(false);
    let body = if is_text {
        resp.text().await.ok().map(|t| snippet(&t))
    } else {
        None
    };
    let error = if status == StatusCode::NOT_FOUND {
        Error::NotFound(url)
    } else {
        Error::Http {
            url,
            status: status.as_u16(),
            body,
        }
    };
    Err(Failure { error, retry_after })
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

/// Refuses an HTML page sent in place of a file.
pub(crate) fn check_not_html(resp: &Response, url: &Url) -> Result<()> {
    let html = resp
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.starts_with("text/html"));
    if html {
        return Err(Error::Http {
            url: url.to_string(),
            status: resp.status().as_u16(),
            body: Some("server returned an HTML page instead of a file".into()),
        });
    }
    Ok(())
}

/// Why one attempt at a request failed.
pub(crate) struct Failure {
    error: Error,
    /// How long the server asked to wait before another attempt.
    retry_after: Option<Duration>,
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Failure {
            error,
            retry_after: None,
        }
    }
}

/// The attempts at one request, see [`Client::retries`].
pub(crate) struct Retries<'a> {
    client: &'a Client,
    url: &'a Url,
    class: QuotaClass,
    attempt: u32,
}

impl Retries<'_> {
    /// Waits before the next attempt, or returns the error to give up with.
    pub(crate) async fn after(&mut self, failure: Failure) -> Result<()> {
        let Failure { error, retry_after } = failure;
        let policy = &self.client.inner.retry;
        if let Some(wait) = retry_after.filter(|w| *w > policy.max_retry_after)
            && error.is_retryable()
        {
            return Err(Error::RetryLater {
                url: self.url.to_string(),
                status: error.status().unwrap_or_default(),
                wait,
            });
        }
        if !error.is_retryable() || self.attempt >= policy.max_attempts {
            return Err(if self.attempt > 1 {
                Error::RetriesExhausted {
                    url: self.url.to_string(),
                    attempts: self.attempt,
                    last: Box::new(error),
                }
            } else {
                error
            });
        }
        let delay = retry_after.unwrap_or_else(|| policy.backoff_for(self.attempt));
        tracing::warn!(url = %self.url, attempt = self.attempt, ?delay, %error, "retrying");
        self.attempt += 1;
        if retry_after.is_some() {
            // Applies to every request of the class; `send` waits it out.
            self.client.inner.pacer.hold(self.class, delay);
        } else {
            tokio::time::sleep(delay).await;
        }
        Ok(())
    }
}

/// Reads a `Retry-After` header: a number of seconds or an HTTP date.
fn parse_retry_after(value: &str, now: SystemTime) -> Option<Duration> {
    let value = value.trim();
    if let Ok(seconds) = value.parse() {
        return Some(Duration::from_secs(seconds));
    }
    let date = jiff::fmt::rfc2822::DateTimeParser::new()
        .parse_timestamp(value)
        .ok()?;
    let date = SystemTime::try_from(date).ok()?;
    // A date in the past: the wait is over.
    Some(date.duration_since(now).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The client is built with TLS: on an `https` address it opens a
    /// connection and starts a handshake. Without TLS it fails before it
    /// connects, on every request to the BnF.
    #[tokio::test]
    async fn speaks_tls() {
        use tokio::io::AsyncReadExt;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("https://{}", listener.local_addr().unwrap());
        let client = Client::builder().base_url(&base).unwrap().build().unwrap();
        let request = tokio::spawn(async move {
            let url = client.url("/anything").unwrap();
            client.get_text(url).await
        });
        let accepted = tokio::time::timeout(Duration::from_secs(10), listener.accept()).await;
        let (mut stream, _) = accepted.expect("the client connects").unwrap();
        let mut first = [0u8; 1];
        stream.read_exact(&mut first).await.unwrap();
        // The record type of a TLS handshake.
        assert_eq!(first[0], 0x16);
        request.abort();
    }

    #[test]
    fn reads_retry_after() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_445_412_420);
        let parse = |s| parse_retry_after(s, now);
        assert_eq!(parse(" 12 "), Some(Duration::from_secs(12)));
        assert_eq!(
            parse("Wed, 21 Oct 2015 07:28:00 GMT"),
            Some(Duration::from_secs(60))
        );
        assert_eq!(parse("Wed, 21 Oct 2015 07:00:00 GMT"), Some(Duration::ZERO));
        assert_eq!(parse("soon"), None);
    }

    #[test]
    fn backoff_grows_and_is_never_shortened() {
        let policy = RetryPolicy::default();
        for (attempt, seconds) in [(1, 1), (2, 2), (3, 4), (20, 60)] {
            let base = Duration::from_secs(seconds);
            let delay = policy.backoff_for(attempt);
            assert!(delay >= base && delay <= base * 5 / 4, "{delay:?}");
        }
    }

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
