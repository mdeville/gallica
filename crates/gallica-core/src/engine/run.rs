//! Downloading the items of a plan.

use rust_i18n::t;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures::StreamExt;
use gallica::document::{OaiRecord, Pagination};
use gallica::download::DownloadOptions;
use gallica::{Ark, Client, Error as SdkError};
use serde::Deserialize;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use tokio_util::task::AbortOnDropHandle;

use super::{EventSender, blocked, is_blocked, retry_later};
use crate::files::is_fatal;
use crate::job::{self, DoneMarker, ItemMetadata, JobFile, PeriodicalFile};
use crate::layout;
use crate::log::LogLevel;
use crate::messages::{Event, ItemOutcome, Present};
use crate::settings::{Settings, VariantSpec};
use crate::state::{ItemId, Plan, PlanItem, Resolved};

/// Views of an item in progress at once. The client allows fewer downloads
/// at a time; the others are ready to take their place.
const CONCURRENT_VIEWS: usize = 4;

/// A run: what to download and how to control it.
pub(super) struct Run {
    pub(super) client: Client,
    pub(super) tx: EventSender,
    pub(super) pause: watch::Receiver<bool>,
    /// May change during the run.
    pub(super) left_out: watch::Receiver<HashSet<Ark>>,
    pub(super) cancel: CancellationToken,
    pub(super) resolved: Resolved,
    pub(super) plan: Arc<Plan>,
    pub(super) settings: Settings,
}

enum ItemError {
    /// Gallica refuses our requests; stop everything.
    Blocked,
    /// The other items would fail as well; stop everything.
    Fatal(String),
    /// This item failed; continue with the next.
    Failed(String),
}

impl From<SdkError> for ItemError {
    fn from(e: SdkError) -> Self {
        match &e {
            _ if is_blocked(&e) => ItemError::Blocked,
            SdkError::RetryLater { wait, .. } => ItemError::Fatal(retry_later(*wait)),
            SdkError::Io { source, .. } if is_fatal(source) => ItemError::Fatal(e.to_string()),
            _ => ItemError::Failed(e.to_string()),
        }
    }
}

impl From<std::io::Error> for ItemError {
    fn from(e: std::io::Error) -> Self {
        let message = t!("file error: %{error}", error = e).into_owned();
        if is_fatal(&e) {
            ItemError::Fatal(message)
        } else {
            ItemError::Failed(message)
        }
    }
}

/// What is known of an item before its images are fetched.
enum Prepared {
    /// Complete since a previous run.
    Done { views: u32 },
    /// To download.
    Todo {
        record: Box<OaiRecord>,
        pagination: Pagination,
    },
}

type Preparation = AbortOnDropHandle<Result<Prepared, ItemError>>;

impl Run {
    /// Downloads the items of the plan, or those in `only`.
    pub(super) async fn execute(self, only: Option<Vec<ItemId>>) {
        let target_dir = layout::target_dir(&self.settings.output_dir, &self.resolved);
        let previous_variant = match self.prepare_target_dir(&target_dir) {
            Ok(variant) => variant,
            Err(e) => {
                self.send(Event::RunFailed(format!("{}: {e}", target_dir.display())));
                self.send(Event::RunFinished {
                    failed: 0,
                    cancelled: false,
                });
                return;
            }
        };
        self.log(
            LogLevel::Info,
            t!("Writing to %{folder}", folder = target_dir.display()).into_owned(),
        );

        let only: Option<HashSet<ItemId>> = only.map(|ids| ids.into_iter().collect());
        let mut items: Vec<&PlanItem> = self.plan.items.iter().collect();
        if let Some(only) = only {
            items.retain(|i| only.contains(&i.id));
        }

        let mut failed = 0u32;
        let mut cancelled = false;
        // The metadata of an item is asked while the images of the one before
        // are fetched, so that the downloads do not wait for it.
        let mut next: Option<(ItemId, Preparation)> = None;
        for (n, item) in items.iter().enumerate() {
            self.wait_if_paused().await;
            if self.cancel.is_cancelled() {
                cancelled = true;
                break;
            }
            if self.is_left_out(item) {
                continue;
            }
            self.send(Event::ItemStarted(item.id));
            let dir = layout::item_dir(&target_dir, &self.resolved, item);
            let preparation = match next.take() {
                Some((id, preparation)) if id == item.id => preparation,
                _ => self.prepare(item, &dir),
            };
            let work = async {
                let prepared = preparation
                    .await
                    .map_err(|e| ItemError::Failed(e.to_string()))??;
                match prepared {
                    Prepared::Done { views } => Ok(ItemOutcome::Skipped { views }),
                    Prepared::Todo { record, pagination } => {
                        let mut following = items[n + 1..].iter();
                        next = following.find(|i| !self.is_left_out(i)).map(|following| {
                            let dir = layout::item_dir(&target_dir, &self.resolved, following);
                            (following.id, self.prepare(following, &dir))
                        });
                        self.download(item, &dir, *record, pagination, previous_variant)
                            .await
                    }
                }
            };
            // Dropping the work stops it wherever it waits: for a quota, for
            // a retry or for an answer.
            let result = tokio::select! {
                biased;
                _ = self.cancel.cancelled() => None,
                result = work => Some(result),
            };
            let (result, stop) = match result {
                None => {
                    cancelled = true;
                    (Err(t!("cancelled").into_owned()), Some(None))
                }
                Some(Ok(outcome)) => (Ok(outcome), None),
                Some(Err(ItemError::Failed(message))) => (Err(message), None),
                Some(Err(ItemError::Fatal(message))) => {
                    (Err(message.clone()), Some(Some(Event::RunFailed(message))))
                }
                Some(Err(ItemError::Blocked)) => (
                    Err(t!("blocked by Gallica").into_owned()),
                    Some(Some(Event::Blocked(blocked()))),
                ),
            };
            if result.is_err() && !cancelled {
                failed += 1;
            }
            self.send(Event::ItemFinished {
                item: item.id,
                result,
            });
            if let Some(reason) = stop {
                if let Some(event) = reason {
                    self.send(event);
                }
                break;
            }
        }
        self.send(Event::RunFinished { failed, cancelled });
    }

    fn is_left_out(&self, item: &PlanItem) -> bool {
        self.left_out.borrow().contains(&item.ark)
    }

    fn send(&self, event: Event) {
        let _ = self.tx.send(event);
    }

    fn log(&self, level: LogLevel, message: String) {
        self.send(Event::Log(level, message));
    }

    async fn wait_if_paused(&self) {
        let mut pause = self.pause.clone();
        tokio::select! {
            _ = pause.wait_for(|paused| !paused) => {}
            _ = self.cancel.cancelled() => {}
        }
    }

    /// Writes the files that describe the target. Returns the variant of the
    /// previous run in the same folder.
    fn prepare_target_dir(&self, target_dir: &Path) -> std::io::Result<Option<VariantSpec>> {
        std::fs::create_dir_all(target_dir)?;
        if let Resolved::Periodical {
            ark,
            title,
            years,
            total_issues,
        } = &self.resolved
        {
            job::write_json(
                &target_dir.join(layout::PERIODICAL_FILE),
                &PeriodicalFile {
                    ark: ark.clone(),
                    title: title.clone(),
                    years: years.clone(),
                    total_issues: *total_issues,
                },
            )?;
        }
        let job_path = target_dir.join(layout::JOB_FILE);
        let previous = job::read_json::<JobFile>(&job_path)
            .ok()
            .map(|j| j.settings.variant);
        job::write_json(
            &job_path,
            &JobFile {
                version: job::JOB_VERSION,
                input: self.resolved.ark().gallica_url().to_string(),
                resolved: self.resolved.clone(),
                settings: self.settings.for_job(),
                plan: self.plan.clone(),
                left_out: {
                    let items = self.plan.items.iter();
                    let left_out = items.filter(|i| self.is_left_out(i));
                    left_out.map(|i| i.ark.clone()).collect()
                },
                saved_at: job::now_unix(),
            },
        )?;
        Ok(previous)
    }

    /// Starts looking up an item: is it complete, else what is in it?
    fn prepare(&self, item: &PlanItem, dir: &Path) -> Preparation {
        let client = self.client.clone();
        let ark = item.ark.clone();
        let there = views_present(dir, &self.settings);
        AbortOnDropHandle::new(tokio::spawn(async move {
            if let Some(views) = there {
                return Ok(Prepared::Done { views });
            }
            let (record, pagination) =
                tokio::try_join!(client.oai_record(&ark), client.pagination(&ark))?;
            Ok(Prepared::Todo {
                record: Box::new(record),
                pagination,
            })
        }))
    }

    /// Downloads one item into its folder.
    async fn download(
        &self,
        item: &PlanItem,
        dir: &Path,
        record: OaiRecord,
        pagination: Pagination,
        previous_variant: Option<VariantSpec>,
    ) -> Result<ItemOutcome, ItemError> {
        std::fs::create_dir_all(dir)?;
        let wanted = self.settings.variant;
        let present = images_variant(dir, previous_variant)?.filter(|v| *v != wanted);
        let views = views_of(&pagination);
        let view_count = views.len() as u32;
        let mut metadata = ItemMetadata {
            ark: item.ark.clone(),
            record,
            pagination,
            variant: Some(present.unwrap_or(wanted)),
        };
        let metadata_path = dir.join(layout::METADATA_FILE);
        job::write_json(&metadata_path, &metadata)?;
        self.send(Event::ItemViews {
            item: item.id,
            total: view_count,
        });

        // Images of another variant have the same names. They stay until all
        // of their replacements are there: a run that stops in between leaves
        // neither a gap nor a mix.
        let staging = layout::staging_dir(dir, wanted);
        let images_dir = if present.is_some() { &staging } else { dir };
        let failures = self.fetch_images(item, images_dir, views).await?;
        if failures > 0 {
            return Err(ItemError::Failed(
                t!("%{count} views failed", count = failures).into_owned(),
            ));
        }
        if present.is_some() {
            replace_images(&staging, dir)?;
            metadata.variant = Some(wanted);
            job::write_json(&metadata_path, &metadata)?;
        }
        remove_staging(dir)?;

        let text = self.settings.save_text && self.save_text(item, dir).await?;
        job::write_json(
            &dir.join(layout::DONE_FILE),
            &DoneMarker {
                ark: item.ark.clone(),
                variant: wanted,
                views: view_count,
                text,
                finished_at: job::now_unix(),
            },
        )?;
        Ok(ItemOutcome::Done)
    }

    /// Fetches the images of an item and returns how many failed.
    async fn fetch_images(
        &self,
        item: &PlanItem,
        dir: &Path,
        views: Vec<(u32, Option<u32>)>,
    ) -> Result<u32, ItemError> {
        let variant = self.settings.image_variant();
        let options = DownloadOptions::new().overwrite(self.settings.overwrite);
        let options = &options;
        let mut downloads = futures::stream::iter(views)
            .map(|(view, master_width)| async move {
                self.wait_if_paused().await;
                let variant = variant.for_master_width(master_width);
                let path = dir.join(layout::view_file_name(&variant, view));
                let result = self
                    .client
                    .download_view(&item.ark, view, &variant, &path, options)
                    .await;
                (view, result)
            })
            .buffer_unordered(CONCURRENT_VIEWS);
        let mut failures = 0;
        while let Some((view, result)) = downloads.next().await {
            match result.map_err(ItemError::from) {
                Ok(out) => self.send(Event::ViewDone {
                    item: item.id,
                    view,
                    bytes: if out.skipped { 0 } else { out.bytes },
                    skipped: out.skipped,
                }),
                Err(ItemError::Failed(error)) => {
                    failures += 1;
                    self.send(Event::ViewFailed {
                        item: item.id,
                        view,
                        error,
                    });
                }
                Err(stop) => return Err(stop),
            }
        }
        Ok(failures)
    }

    /// Saves the plain text of an item. Returns `false` if there is none to
    /// be had, which does not make the item fail.
    async fn save_text(&self, item: &PlanItem, dir: &Path) -> Result<bool, ItemError> {
        let path = dir.join(layout::TEXT_FILE);
        if !self.settings.overwrite && path.exists() {
            return Ok(true);
        }
        match self.client.text(&item.ark, None).await {
            Ok(text) => {
                crate::files::write_atomic(&path, &text)?;
                Ok(true)
            }
            Err(e) => match ItemError::from(e) {
                ItemError::Failed(e) => {
                    self.log(
                        LogLevel::Warn,
                        t!(
                            "%{ark}: text not saved: %{error}",
                            ark = item.ark.name(),
                            error = e
                        )
                        .into_owned(),
                    );
                    Ok(false)
                }
                stop => Err(stop),
            },
        }
    }
}

/// Views of the item in a folder, if it is complete there with these settings:
/// it is not downloaded again.
fn views_present(dir: &Path, settings: &Settings) -> Option<u32> {
    if settings.overwrite {
        return None;
    }
    let marker = job::read_json::<DoneMarker>(&dir.join(layout::DONE_FILE)).ok()?;
    let same = marker.variant == settings.variant && (marker.text || !settings.save_text);
    same.then_some(marker.views)
}

/// The items a run would skip. Reads a file per item.
pub(super) fn present(resolved: &Resolved, items: &[PlanItem], settings: &Settings) -> Present {
    let target_dir = layout::target_dir(&settings.output_dir, resolved);
    items
        .iter()
        .filter_map(|item| {
            let dir = layout::item_dir(&target_dir, resolved, item);
            Some((item.id, views_present(&dir, settings)?))
        })
        .collect()
}

/// Each view with the width of its master image, when the page list has it:
/// Gallica refuses a width above it.
fn views_of(pagination: &Pagination) -> Vec<(u32, Option<u32>)> {
    if pagination.pages.is_empty() {
        (1..=pagination.view_count()).map(|v| (v, None)).collect()
    } else {
        pagination
            .pages
            .iter()
            .map(|p| (p.order, p.width))
            .collect()
    }
}

/// The variant of the images in an item folder, if there are any and it is
/// known. `previous` is the variant of the last run, for the folders of older
/// versions that were left incomplete.
fn images_variant(
    dir: &Path,
    previous: Option<VariantSpec>,
) -> std::io::Result<Option<VariantSpec>> {
    /// The part of `metadata.json` and `done.json` read here.
    #[derive(Deserialize)]
    struct Variant {
        #[serde(default)]
        variant: Option<VariantSpec>,
    }

    let mut has_images = false;
    for entry in std::fs::read_dir(dir)? {
        if layout::is_view_file_name(&entry?.file_name().to_string_lossy()) {
            has_images = true;
            break;
        }
    }
    if !has_images {
        return Ok(None);
    }
    Ok([layout::METADATA_FILE, layout::DONE_FILE]
        .iter()
        .find_map(|file| job::read_json::<Variant>(&dir.join(file)).ok()?.variant)
        .or(previous))
}

/// Moves the images of `staging` over those of `dir`.
fn replace_images(staging: &Path, dir: &Path) -> std::io::Result<()> {
    // From here on the marker of the previous variant is wrong.
    remove_if_present(std::fs::remove_file(dir.join(layout::DONE_FILE)))?;
    let images: Vec<PathBuf> = std::fs::read_dir(staging)?
        .map(|entry| Ok(entry?.path()))
        .collect::<std::io::Result<_>>()?;
    for image in images {
        if let Some(name) = image.file_name() {
            std::fs::rename(&image, dir.join(name))?;
        }
    }
    Ok(())
}

/// Removes the staging folders, also those of variants given up since.
fn remove_staging(dir: &Path) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with(layout::STAGING_PREFIX)
        {
            remove_if_present(std::fs::remove_dir_all(entry.path()))?;
        }
    }
    Ok(())
}

fn remove_if_present(result: std::io::Result<()>) -> std::io::Result<()> {
    match result {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}
