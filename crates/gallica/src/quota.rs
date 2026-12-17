//! Usage quotas published by the BnF for the Gallica APIs.
//!
//! The API gateway (`openapi.bnf.fr`) enforces per-minute limits per client
//! address: a ceiling shared by every Gallica API, a limit of its own on
//! several operations, and a transfer volume on the IIIF Image API. It
//! answers HTTP 429 beyond them (see
//! <https://api.bnf.fr/fr/conditions-dutilisation-et-quotas-des-api-gallica>).
//! The client applies these limits itself so that a well-behaved bulk
//! download never trips them.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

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
/// grants you a higher quota). `None` means "unlimited".
///
/// Serialised, no limit is written `"unlimited"`; a limit left out keeps the
/// BnF's figure, so that overriding one never lifts the others.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Quotas {
    /// Ceiling shared by every request to the gateway (BnF: 150).
    #[serde(with = "limit")]
    pub requests_per_minute: Option<u32>,
    /// SRU searches (BnF: 10).
    #[serde(with = "limit")]
    pub searches_per_minute: Option<u32>,
    /// Pre-computed preview images (BnF: 50).
    #[serde(with = "limit")]
    pub previews_per_minute: Option<u32>,
    /// `texteBrut` exports of whole documents (BnF: 6).
    #[serde(with = "limit")]
    pub document_texts_per_minute: Option<u32>,
    /// `texteBrut` exports of single views (BnF: 20).
    #[serde(with = "limit")]
    pub view_texts_per_minute: Option<u32>,
    /// ALTO OCR files (BnF: 6).
    #[serde(with = "limit")]
    pub altos_per_minute: Option<u32>,
    /// IIIF Presentation manifests (BnF: 5).
    #[serde(with = "limit")]
    pub manifests_per_minute: Option<u32>,
    /// IIIF Image `info.json` (BnF: 100).
    #[serde(with = "limit")]
    pub iiif_infos_per_minute: Option<u32>,
    /// IIIF Image requests (BnF: 100).
    #[serde(with = "limit")]
    pub iiif_images_per_minute: Option<u32>,
    /// Bytes transferred by the IIIF Image API per minute (BnF: 15 MB).
    #[serde(with = "limit")]
    pub iiif_bytes_per_minute: Option<u64>,
    /// PDF exports from `gallica.bnf.fr` (4, the last figure the BnF
    /// published for them).
    #[serde(with = "limit")]
    pub pdfs_per_minute: Option<u32>,
}

/// A limit as a number, or `"unlimited"`. `null`, which older job files
/// hold, reads as unlimited too.
mod limit {
    use std::fmt;
    use std::marker::PhantomData;

    use serde::de::{Deserializer, Error, Visitor};
    use serde::ser::Serializer;

    const UNLIMITED: &str = "unlimited";

    pub(super) fn serialize<T, S>(limit: &Option<T>, serializer: S) -> Result<S::Ok, S::Error>
    where
        T: Copy + Into<u64>,
        S: Serializer,
    {
        match limit {
            Some(n) => serializer.serialize_u64((*n).into()),
            None => serializer.serialize_str(UNLIMITED),
        }
    }

    pub(super) fn deserialize<'de, T, D>(deserializer: D) -> Result<Option<T>, D::Error>
    where
        T: TryFrom<u64>,
        D: Deserializer<'de>,
    {
        deserializer.deserialize_any(LimitVisitor(PhantomData))
    }

    struct LimitVisitor<T>(PhantomData<T>);

    impl<T: TryFrom<u64>> Visitor<'_> for LimitVisitor<T> {
        type Value = Option<T>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "a number or \"{UNLIMITED}\"")
        }

        fn visit_u64<E: Error>(self, n: u64) -> Result<Self::Value, E> {
            T::try_from(n)
                .map(Some)
                .map_err(|_| E::custom(format!("limit {n} is too large")))
        }

        fn visit_i64<E: Error>(self, n: i64) -> Result<Self::Value, E> {
            let n = u64::try_from(n).map_err(|_| E::custom(format!("negative limit {n}")))?;
            self.visit_u64(n)
        }

        fn visit_str<E: Error>(self, s: &str) -> Result<Self::Value, E> {
            if s.trim().eq_ignore_ascii_case(UNLIMITED) {
                return Ok(None);
            }
            match s.trim().parse() {
                Ok(n) => self.visit_u64(n),
                Err(_) => Err(E::invalid_value(serde::de::Unexpected::Str(s), &self)),
            }
        }

        fn visit_unit<E: Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_none<E: Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
    }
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

/// The requests of the last [`WINDOW`], at most `limit` of them.
struct SlidingWindow {
    limit: usize,
    sent: VecDeque<Instant>,
}

impl SlidingWindow {
    fn new(limit: u32) -> Self {
        SlidingWindow {
            limit: limit.max(1) as usize,
            sent: VecDeque::new(),
        }
    }

    /// When the next request may be sent.
    fn ready_at(&mut self, now: Instant) -> Instant {
        while self
            .sent
            .front()
            .is_some_and(|t| now.duration_since(*t) >= WINDOW)
        {
            self.sent.pop_front();
        }
        match self.sent.front() {
            Some(oldest) if self.sent.len() >= self.limit => *oldest + WINDOW,
            _ => now,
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
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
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

/// Everything that paces requests: the quotas of each class, the ceiling they
/// share, the least delay between two requests and the waits the server asked
/// for.
pub(crate) struct Pacer {
    interval: Duration,
    state: Mutex<PacerState>,
    iiif_bandwidth: Option<BandwidthLimiter>,
    hook: Option<QuotaWaitHook>,
}

struct PacerState {
    overall: Option<SlidingWindow>,
    classes: HashMap<QuotaClass, SlidingWindow>,
    /// Classes the server asked to leave alone until a given time.
    held: HashMap<QuotaClass, Instant>,
    /// When the delay between two requests is over.
    next_allowed: Instant,
}

impl PacerState {
    /// When the quotas and the server allow a request of this class.
    fn ready_at(&mut self, class: QuotaClass, now: Instant) -> Instant {
        let mut ready = self.held.get(&class).copied().unwrap_or(now).max(now);
        if let Some(window) = self.classes.get_mut(&class) {
            ready = ready.max(window.ready_at(now));
        }
        if !class.is_legacy()
            && let Some(window) = &mut self.overall
        {
            ready = ready.max(window.ready_at(now));
        }
        ready
    }

    fn record(&mut self, class: QuotaClass, now: Instant) {
        if let Some(window) = self.classes.get_mut(&class) {
            window.sent.push_back(now);
        }
        if !class.is_legacy()
            && let Some(window) = &mut self.overall
        {
            window.sent.push_back(now);
        }
    }
}

impl Pacer {
    pub(crate) fn new(q: &Quotas, interval: Duration, hook: Option<QuotaWaitHook>) -> Self {
        Pacer {
            interval,
            state: Mutex::new(PacerState {
                overall: q.requests_per_minute.map(SlidingWindow::new),
                classes: QuotaClass::ALL
                    .into_iter()
                    .filter_map(|c| Some((c, SlidingWindow::new(q.per_minute(c)?))))
                    .collect(),
                held: HashMap::new(),
                next_allowed: Instant::now(),
            }),
            iiif_bandwidth: q
                .iiif_bytes_per_minute
                .map(|b| BandwidthLimiter::new(b / 60)),
            hook,
        }
    }

    /// Waits until a request of this class may be sent, then records it. A
    /// request is counted against every limit at once and only when it is
    /// about to be sent: counted earlier, its slot could be given back while
    /// it still waits for another limit.
    ///
    /// Dropping the future while it waits uses up nothing.
    pub(crate) async fn acquire(&self, class: QuotaClass) {
        loop {
            let (quota_wait, delay) = {
                let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                let now = Instant::now();
                let quota_wait = state.ready_at(class, now) - now;
                let delay = state.next_allowed.saturating_duration_since(now);
                if quota_wait.is_zero() && delay.is_zero() {
                    state.record(class, now);
                    state.next_allowed = now + self.interval;
                    return;
                }
                (quota_wait, delay)
            };
            if !quota_wait.is_zero() {
                tracing::debug!(?class, wait = ?quota_wait, "quota reached, waiting");
                if let Some(hook) = &self.hook {
                    hook(class, quota_wait);
                }
            }
            tokio::time::sleep(quota_wait.max(delay)).await;
        }
    }

    /// Sends no request of this class for `wait`, as the server asked.
    pub(crate) fn hold(&self, class: QuotaClass, wait: Duration) {
        let until = Instant::now() + wait;
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let held = state.held.entry(class).or_insert(until);
        *held = (*held).max(until);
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
        let set = Pacer::new(
            &Quotas {
                requests_per_minute: Some(3),
                searches_per_minute: Some(2),
                pdfs_per_minute: Some(1),
                ..Quotas::unlimited()
            },
            Duration::ZERO,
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

    fn pacer(quotas: Quotas) -> Pacer {
        Pacer::new(&quotas, Duration::ZERO, None)
    }

    #[tokio::test(start_paused = true)]
    async fn a_class_blocks_past_its_limit() {
        let set = pacer(Quotas {
            pdfs_per_minute: Some(3),
            ..Quotas::unlimited()
        });
        let start = Instant::now();
        for _ in 0..3 {
            set.acquire(QuotaClass::Pdf).await;
        }
        assert_eq!(Instant::now(), start);
        set.acquire(QuotaClass::Pdf).await;
        assert!(Instant::now() - start >= WINDOW);
        // The window has slid: two more go through, the third waits again.
        let t = Instant::now();
        set.acquire(QuotaClass::Pdf).await;
        set.acquire(QuotaClass::Pdf).await;
        assert_eq!(Instant::now(), t);
        set.acquire(QuotaClass::Pdf).await;
        assert!(Instant::now() - t >= Duration::from_secs(1));
    }

    #[tokio::test(start_paused = true)]
    async fn waiting_for_the_ceiling_uses_no_class_slot() {
        let set = pacer(Quotas {
            requests_per_minute: Some(3),
            previews_per_minute: Some(2),
            ..Quotas::unlimited()
        });
        for _ in 0..3 {
            set.acquire(QuotaClass::Default).await;
        }
        // Both previews wait for the ceiling and leave at the same time...
        tokio::join!(
            set.acquire(QuotaClass::Preview),
            set.acquire(QuotaClass::Preview)
        );
        // ...so the third belongs to the next window.
        let sent = Instant::now();
        set.acquire(QuotaClass::Preview).await;
        assert!(Instant::now() - sent >= WINDOW);
    }

    #[tokio::test(start_paused = true)]
    async fn requests_are_spaced_and_held() {
        let set = Pacer::new(&Quotas::unlimited(), Duration::from_millis(400), None);
        let start = Instant::now();
        set.acquire(QuotaClass::Preview).await;
        set.acquire(QuotaClass::Default).await;
        assert!(Instant::now() - start >= Duration::from_millis(400));
        set.hold(QuotaClass::Preview, Duration::from_secs(30));
        set.hold(QuotaClass::Preview, Duration::from_secs(5));
        let held = Instant::now();
        set.acquire(QuotaClass::Default).await;
        assert!(Instant::now() - held < Duration::from_secs(1));
        set.acquire(QuotaClass::Preview).await;
        assert!(Instant::now() - held >= Duration::from_secs(30));
    }

    #[test]
    fn a_limit_left_out_keeps_the_bnf_figure() {
        let q: Quotas = serde_json::from_str(
            r#"{"document_texts_per_minute": 10, "pdfs_per_minute": "unlimited", "altos_per_minute": null}"#,
        )
        .unwrap();
        assert_eq!(
            q,
            Quotas {
                document_texts_per_minute: Some(10),
                pdfs_per_minute: None,
                altos_per_minute: None,
                ..Quotas::bnf()
            }
        );
        for q in [Quotas::bnf(), Quotas::unlimited()] {
            let json = serde_json::to_string(&q).unwrap();
            assert_eq!(serde_json::from_str::<Quotas>(&json).unwrap(), q);
        }
        assert!(serde_json::from_str::<Quotas>(r#"{"pdfs_per_minute": -1}"#).is_err());
        assert!(serde_json::from_str::<Quotas>(r#"{"pdfs_per_minute": "lots"}"#).is_err());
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
