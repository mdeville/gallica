//! Usage quotas published by the BnF for the Gallica APIs.
//!
//! The API gateway (`openapi.bnf.fr`) enforces per-minute limits per client
//! address: a ceiling shared by every Gallica API, a limit of its own on
//! several operations, and a transfer volume on the IIIF Image API. It
//! answers HTTP 429 beyond them (see
//! <https://api.bnf.fr/fr/conditions-dutilisation-et-quotas-des-api-gallica>).
//! The client applies these limits itself so that a well-behaved bulk
//! download never trips them.

use std::collections::VecDeque;
use std::time::Duration;

use std::sync::Arc;

use tokio::sync::Mutex;
use tokio::time::Instant;

/// Called when a request has to wait for a quota: `(class, wait)`.
pub type QuotaWaitHook = Arc<dyn Fn(QuotaClass, Duration) + Send + Sync>;

/// The family a request belongs to for quota purposes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub enum QuotaClass {
    /// Operations without a limit of their own: `Issues`, `OAIRecord`,
    /// `Pagination`, `Toc`, `ContentSearch`. Only the shared ceiling applies.
    Default,
    /// SRU searches.
    Search,
    /// Pre-computed preview images (`thumbnail` to `highres`).
    Preview,
    /// Plain text (`texteBrut`) of a whole document.
    DocumentText,
    /// Plain text (`texteBrut`) of one view or a range of views.
    ViewText,
    /// ALTO OCR of one view.
    Alto,
    /// IIIF Presentation manifests.
    Manifest,
    /// IIIF Image `info.json`.
    IiifInfo,
    /// IIIF Image requests, also counted against the transfer volume.
    IiifImage,
    /// PDF exports, still served by `gallica.bnf.fr` outside the gateway.
    Pdf,
}

impl QuotaClass {
    /// Every class, for menus and tables.
    pub const ALL: [QuotaClass; 10] = [
        QuotaClass::Default,
        QuotaClass::Search,
        QuotaClass::Preview,
        QuotaClass::DocumentText,
        QuotaClass::ViewText,
        QuotaClass::Alto,
        QuotaClass::Manifest,
        QuotaClass::IiifInfo,
        QuotaClass::IiifImage,
        QuotaClass::Pdf,
    ];

    /// `true` for requests made to `gallica.bnf.fr` rather than the gateway,
    /// which do not count against the shared ceiling.
    pub fn is_legacy(self) -> bool {
        self == QuotaClass::Pdf
    }
}

/// Per-minute request limits and transfer volume.
///
/// The defaults are the figures published by the BnF. Use
/// [`Quotas::unlimited`] to disable them (for a mock server, or if the BnF
/// grants you a higher quota). A missing limit means "unlimited".
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Quotas {
    /// Ceiling shared by every request to the gateway (BnF: 150).
    pub requests_per_minute: Option<u32>,
    /// SRU searches (BnF: 10).
    pub searches_per_minute: Option<u32>,
    /// Pre-computed preview images (BnF: 50).
    pub previews_per_minute: Option<u32>,
    /// `texteBrut` exports of whole documents (BnF: 6).
    pub document_texts_per_minute: Option<u32>,
    /// `texteBrut` exports of single views (BnF: 20).
    pub view_texts_per_minute: Option<u32>,
    /// ALTO OCR files (BnF: 6).
    pub altos_per_minute: Option<u32>,
    /// IIIF Presentation manifests (BnF: 5).
    pub manifests_per_minute: Option<u32>,
    /// IIIF Image `info.json` (BnF: 100).
    pub iiif_infos_per_minute: Option<u32>,
    /// IIIF Image requests (BnF: 100).
    pub iiif_images_per_minute: Option<u32>,
    /// Bytes transferred by the IIIF Image API per minute (BnF: 15 MB).
    pub iiif_bytes_per_minute: Option<u64>,
    /// PDF exports from `gallica.bnf.fr` (4, the last figure the BnF
    /// published for them).
    pub pdfs_per_minute: Option<u32>,
}

impl Quotas {
    /// The limits published by the BnF.
    pub fn bnf() -> Self {
        Quotas {
            requests_per_minute: Some(150),
            searches_per_minute: Some(10),
            previews_per_minute: Some(50),
            document_texts_per_minute: Some(6),
            view_texts_per_minute: Some(20),
            altos_per_minute: Some(6),
            manifests_per_minute: Some(5),
            iiif_infos_per_minute: Some(100),
            iiif_images_per_minute: Some(100),
            iiif_bytes_per_minute: Some(15_000_000),
            pdfs_per_minute: Some(4),
        }
    }

    /// No limits at all.
    pub fn unlimited() -> Self {
        Quotas {
            requests_per_minute: None,
            searches_per_minute: None,
            previews_per_minute: None,
            document_texts_per_minute: None,
            view_texts_per_minute: None,
            altos_per_minute: None,
            manifests_per_minute: None,
            iiif_infos_per_minute: None,
            iiif_images_per_minute: None,
            iiif_bytes_per_minute: None,
            pdfs_per_minute: None,
        }
    }
}

impl Quotas {
    /// The per-minute limit of a class itself, if any. The shared ceiling
    /// ([`Quotas::requests_per_minute`]) comes on top of it.
    pub fn per_minute(&self, class: QuotaClass) -> Option<u32> {
        match class {
            QuotaClass::Default => None,
            QuotaClass::Search => self.searches_per_minute,
            QuotaClass::Preview => self.previews_per_minute,
            QuotaClass::DocumentText => self.document_texts_per_minute,
            QuotaClass::ViewText => self.view_texts_per_minute,
            QuotaClass::Alto => self.altos_per_minute,
            QuotaClass::Manifest => self.manifests_per_minute,
            QuotaClass::IiifInfo => self.iiif_infos_per_minute,
            QuotaClass::IiifImage => self.iiif_images_per_minute,
            QuotaClass::Pdf => self.pdfs_per_minute,
        }
    }

    /// The least time `count` requests of a class can take under the limit
    /// of that class, ignoring transfer time. `None` when unlimited.
    pub fn minimum_duration(&self, class: QuotaClass, count: u64) -> Option<Duration> {
        windows(self.per_minute(class)?, count)
    }

    /// The least time `count` requests of any kind can take under the shared
    /// ceiling. `None` when unlimited.
    pub fn minimum_duration_overall(&self, count: u64) -> Option<Duration> {
        windows(self.requests_per_minute?, count)
    }

    /// The least time it takes to transfer `bytes` with requests of a class.
    /// `None` when the class has no transfer volume (only IIIF images do).
    pub fn minimum_transfer_duration(&self, class: QuotaClass, bytes: u64) -> Option<Duration> {
        if class != QuotaClass::IiifImage {
            return None;
        }
        let per_minute = self.iiif_bytes_per_minute?.max(1);
        if bytes <= per_minute {
            return Some(Duration::ZERO);
        }
        Some(Duration::from_secs_f64(
            (bytes - per_minute) as f64 * 60.0 / per_minute as f64,
        ))
    }
}

fn windows(limit: u32, count: u64) -> Option<Duration> {
    let limit = limit.max(1) as u64;
    if count <= limit {
        return Some(Duration::ZERO);
    }
    // Each full window of `limit` requests after the first costs one minute.
    let windows = count.div_ceil(limit) - 1;
    Some(Duration::from_secs(60 * windows))
}

impl Default for Quotas {
    fn default() -> Self {
        Self::bnf()
    }
}

/// Safety margin added to the one minute window, so that a sliding window
/// on our side never exceeds a fixed window on the server's side.
const WINDOW: Duration = Duration::from_secs(61);

/// Allows at most `limit` acquisitions per sliding [`WINDOW`].
pub(crate) struct RateLimiter {
    limit: u32,
    history: Mutex<VecDeque<Instant>>,
}

impl RateLimiter {
    pub(crate) fn new(limit: u32) -> Self {
        RateLimiter {
            limit: limit.max(1),
            history: Mutex::new(VecDeque::new()),
        }
    }

    /// Waits until a request may be made, then records it.
    pub(crate) async fn acquire(&self, class: QuotaClass, hook: Option<&QuotaWaitHook>) {
        loop {
            let wait = {
                let mut history = self.history.lock().await;
                let now = Instant::now();
                while history
                    .front()
                    .is_some_and(|t| now.duration_since(*t) >= WINDOW)
                {
                    history.pop_front();
                }
                if (history.len() as u32) < self.limit {
                    history.push_back(now);
                    return;
                }
                WINDOW - now.duration_since(*history.front().expect("non-empty"))
            };
            tracing::debug!(?class, ?wait, "quota reached, waiting");
            if let Some(h) = hook {
                h(class, wait);
            }
            tokio::time::sleep(wait).await;
        }
    }
}

/// A token bucket limiting bytes per second, shared by all downloads.
pub(crate) struct BandwidthLimiter {
    rate: f64,
    state: Mutex<(Instant, f64)>,
}

impl BandwidthLimiter {
    pub(crate) fn new(bytes_per_second: u64) -> Self {
        let rate = bytes_per_second.max(1) as f64;
        BandwidthLimiter {
            rate,
            state: Mutex::new((Instant::now(), rate)),
        }
    }

    /// Accounts for `bytes` just received and sleeps if we are ahead of the
    /// allowed rate.
    pub(crate) async fn consume(&self, bytes: usize) {
        let debt = {
            let mut state = self.state.lock().await;
            let (last, tokens) = *state;
            let now = Instant::now();
            let refilled =
                (tokens + now.duration_since(last).as_secs_f64() * self.rate).min(self.rate);
            let remaining = refilled - bytes as f64;
            *state = (now, remaining);
            remaining
        };
        if debt < 0.0 {
            tokio::time::sleep(Duration::from_secs_f64(-debt / self.rate)).await;
        }
    }
}

/// The limiters built from a [`Quotas`].
pub(crate) struct QuotaSet {
    overall: Option<RateLimiter>,
    classes: Vec<(QuotaClass, RateLimiter)>,
    iiif_bandwidth: Option<BandwidthLimiter>,
    hook: Option<QuotaWaitHook>,
}

impl QuotaSet {
    pub(crate) fn new(q: &Quotas, hook: Option<QuotaWaitHook>) -> Self {
        QuotaSet {
            hook,
            overall: q.requests_per_minute.map(RateLimiter::new),
            classes: QuotaClass::ALL
                .into_iter()
                .filter_map(|c| Some((c, RateLimiter::new(q.per_minute(c)?))))
                .collect(),
            iiif_bandwidth: q
                .iiif_bytes_per_minute
                .map(|b| BandwidthLimiter::new(b / 60)),
        }
    }

    pub(crate) async fn acquire(&self, class: QuotaClass) {
        if let Some((_, l)) = self.classes.iter().find(|(c, _)| *c == class) {
            l.acquire(class, self.hook.as_ref()).await;
        }
        if !class.is_legacy()
            && let Some(l) = &self.overall
        {
            l.acquire(class, self.hook.as_ref()).await;
        }
    }

    /// The transfer limiter that applies to the bodies of a class, if any.
    pub(crate) fn bandwidth(&self, class: QuotaClass) -> Option<&BandwidthLimiter> {
        match class {
            QuotaClass::IiifImage => self.iiif_bandwidth.as_ref(),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minimum_duration_estimates() {
        let q = Quotas::bnf();
        assert_eq!(q.minimum_duration(QuotaClass::Default, 10_000), None);
        assert_eq!(
            q.minimum_duration(QuotaClass::Manifest, 5),
            Some(Duration::ZERO)
        );
        assert_eq!(
            q.minimum_duration(QuotaClass::Manifest, 6),
            Some(Duration::from_secs(60))
        );
        assert_eq!(
            q.minimum_duration(QuotaClass::Manifest, 10),
            Some(Duration::from_secs(60))
        );
        assert_eq!(
            q.minimum_duration(QuotaClass::Manifest, 11),
            Some(Duration::from_secs(120))
        );
        assert_eq!(
            q.minimum_duration_overall(151),
            Some(Duration::from_secs(60))
        );
        // 1186 issues x 8 pages of 1.5 MB through IIIF: about 16 hours.
        let pages = 1186 * 8;
        assert_eq!(
            q.minimum_duration(QuotaClass::IiifImage, pages),
            Some(Duration::from_secs(60 * 94))
        );
        let d = q
            .minimum_transfer_duration(QuotaClass::IiifImage, pages * 1_500_000)
            .unwrap();
        assert!(d > Duration::from_secs(15 * 3600) && d < Duration::from_secs(16 * 3600));
        assert_eq!(
            q.minimum_transfer_duration(QuotaClass::Preview, u64::MAX),
            None
        );
        assert_eq!(
            Quotas::unlimited().minimum_duration(QuotaClass::Pdf, 100),
            None
        );
        assert_eq!(Quotas::unlimited().minimum_duration_overall(100_000), None);
    }

    #[tokio::test(start_paused = true)]
    async fn classes_share_the_overall_ceiling() {
        let set = QuotaSet::new(
            &Quotas {
                requests_per_minute: Some(3),
                searches_per_minute: Some(2),
                pdfs_per_minute: Some(1),
                ..Quotas::unlimited()
            },
            None,
        );
        let start = Instant::now();
        set.acquire(QuotaClass::Search).await;
        set.acquire(QuotaClass::Default).await;
        // Requests to the old host are outside the ceiling.
        set.acquire(QuotaClass::Pdf).await;
        set.acquire(QuotaClass::Preview).await;
        assert_eq!(Instant::now(), start);
        set.acquire(QuotaClass::Default).await;
        assert!(Instant::now() - start >= WINDOW);
        assert!(set.bandwidth(QuotaClass::IiifImage).is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn rate_limiter_blocks_past_the_limit() {
        let limiter = RateLimiter::new(3);
        let start = Instant::now();
        for _ in 0..3 {
            limiter.acquire(QuotaClass::Pdf, None).await;
        }
        assert_eq!(Instant::now(), start);
        limiter.acquire(QuotaClass::Pdf, None).await;
        assert!(Instant::now() - start >= WINDOW);
        // The window has slid: two more go through, the third waits again.
        let t = Instant::now();
        limiter.acquire(QuotaClass::Pdf, None).await;
        limiter.acquire(QuotaClass::Pdf, None).await;
        assert_eq!(Instant::now(), t);
        limiter.acquire(QuotaClass::Pdf, None).await;
        assert!(Instant::now() - t >= Duration::from_secs(1));
    }

    #[tokio::test(start_paused = true)]
    async fn bandwidth_limiter_paces_bytes() {
        let limiter = BandwidthLimiter::new(1000);
        let start = Instant::now();
        // One second of burst is free.
        limiter.consume(1000).await;
        assert_eq!(Instant::now(), start);
        // The next 2000 bytes must take about two seconds.
        limiter.consume(2000).await;
        let elapsed = Instant::now() - start;
        assert!(
            elapsed >= Duration::from_secs(2) && elapsed < Duration::from_millis(2100),
            "{elapsed:?}"
        );
    }
}
