//! Resolving a target and building its plan.

use rust_i18n::t;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use futures::{StreamExt, TryStreamExt};
use gallica::document::Issue;
use gallica::{Ark, Client, Error as SdkError, Resource};

use super::{EventSender, failure, is_blocked};
use crate::log::LogLevel;
use crate::messages::{Event, Failure};
use crate::plan;
use crate::search::{SearchPage, SearchRequest, TextMatches, TextSearchRequest};
use crate::settings::Settings;
use crate::state::{Plan, PlanItem, Resolved};

/// Years asked at once while planning. The requests stay spaced and counted
/// by the client: this only hides how long the answers take.
const CONCURRENT_YEARS: usize = 4;

type IssueLists = HashMap<(Ark, u16), Arc<Vec<Issue>>>;

/// The issue lists already fetched, so that changing the years or the number
/// of issues does not ask for them again.
#[derive(Clone, Default)]
pub(super) struct IssueCache(Arc<Mutex<IssueLists>>);

impl IssueCache {
    pub(super) fn clear(&self) {
        self.lists().clear();
    }

    /// The issues of one year, and whether they had to be fetched.
    async fn get(
        &self,
        client: &Client,
        ark: &Ark,
        year: u16,
    ) -> Result<(Arc<Vec<Issue>>, bool), SdkError> {
        let key = (ark.clone(), year);
        if let Some(list) = self.lists().get(&key) {
            return Ok((list.clone(), false));
        }
        let list = Arc::new(client.issues(ark, year).await?.issues);
        self.lists().insert(key, list.clone());
        Ok((list, true))
    }

    fn lists(&self) -> std::sync::MutexGuard<'_, IssueLists> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Finds out what the user's input is.
pub(super) async fn resolve(
    client: &Client,
    issues: &IssueCache,
    input: &str,
) -> Result<Resolved, SdkError> {
    match Resource::parse(input)? {
        Resource::Periodical { ark } => {
            let years = client.issue_years(&ark).await?;
            // The Issues service gives no title: take it from the first issue.
            let mut title = None;
            if let Some(&year) = years.years.first()
                && let Some(first) = issues.get(client, &ark, year).await?.0.first()
            {
                match client.oai_record(&first.ark).await {
                    Ok(rec) => title = rec.dc.title().map(str::to_string),
                    Err(e) if is_blocked(&e) => return Err(e),
                    Err(e) => tracing::warn!(%ark, error = %e, "no title for the periodical"),
                }
            }
            Ok(Resolved::Periodical {
                ark,
                title,
                years: years.years,
                total_issues: years.total_issues,
            })
        }
        Resource::Document { ark, .. } => {
            let record = client.oai_record(&ark).await?;
            let views = match client.pagination(&ark).await {
                Ok(p) => p.view_count(),
                Err(e) if is_blocked(&e) => return Err(e),
                Err(e) => {
                    tracing::warn!(%ark, error = %e, "pagination failed, using the record");
                    record.dc.view_count().unwrap_or(0)
                }
            };
            Ok(Resolved::Document {
                title: record.dc.title().map(str::to_string),
                date: record.dc.date().map(str::to_string),
                typedoc: record.typedoc,
                views,
                rights: record.dc.rights,
                ark,
            })
        }
    }
}

/// Lists what a run would download.
pub(super) async fn build_plan(
    client: &Client,
    issues: &IssueCache,
    tx: &EventSender,
    resolved: &Resolved,
    settings: &Settings,
) -> Result<Plan, SdkError> {
    let max = settings.max_issues.unwrap_or(usize::MAX);
    let mut items = Vec::new();
    match resolved {
        Resolved::Periodical { ark, years, .. } => {
            let selected: Vec<u16> = years
                .iter()
                .copied()
                .filter(|y| settings.years.is_none_or(|(a, b)| (a..=b).contains(y)))
                .collect();
            if selected.is_empty() {
                return Err(SdkError::InvalidArgument(
                    t!("no year of this periodical is within the selected range").into_owned(),
                ));
            }
            // With a maximum, the first years may be enough: ask one by one.
            let at_once = match settings.max_issues {
                Some(_) => 1,
                None => CONCURRENT_YEARS,
            };
            let mut lists = futures::stream::iter(selected)
                .map(|year| async move {
                    let (list, fetched) = issues.get(client, ark, year).await?;
                    Ok::<_, SdkError>((year, list, fetched))
                })
                .buffered(at_once);
            while items.len() < max
                && let Some((year, list, fetched)) = lists.try_next().await?
            {
                if fetched {
                    let message = t!("%{year}: %{count} issues", year = year, count = list.len());
                    let _ = tx.send(Event::Log(LogLevel::Info, message.into_owned()));
                }
                for issue in list.iter().take(max - items.len()) {
                    items.push(PlanItem {
                        id: items.len(),
                        ark: issue.ark.clone(),
                        date: issue.date(),
                        year: Some(issue.year),
                        label: issue.label.clone(),
                        views: None,
                    });
                }
            }
        }
        Resolved::Document {
            ark,
            title,
            date,
            views,
            ..
        } => {
            items.push(PlanItem {
                id: 0,
                ark: ark.clone(),
                date: None,
                year: None,
                label: title.clone().or_else(|| date.clone()).unwrap_or_default(),
                views: Some(*views),
            });
        }
    }
    let estimate = plan::estimate(resolved, &items, settings);
    Ok(Plan { items, estimate })
}

/// Asks the catalogue for one page of results.
pub(super) async fn search(client: &Client, search: &SearchRequest) -> Result<SearchPage, Failure> {
    let query = search.query().map_err(invalid)?;
    let results = client.search(query.clone()).await.map_err(failure)?;
    Ok(SearchPage::new(&query, results))
}

/// Searches the text of one document.
pub(super) async fn search_text(
    client: &Client,
    search: &TextSearchRequest,
) -> Result<TextMatches, Failure> {
    let ark = match Resource::parse(search.target.trim()).map_err(failure)? {
        Resource::Document { ark, .. } => ark,
        Resource::Periodical { ark } => {
            return Err(invalid(
                t!(
                    "%{ark} is a periodical: the text is searched in one issue at a time",
                    ark = ark.name()
                )
                .into_owned(),
            ));
        }
    };
    let results = client
        .content_search(&ark, search.query.trim(), search.view)
        .await
        .map_err(failure)?;
    Ok(TextMatches::new(ark, search, results))
}

/// A request that was not sent.
fn invalid(message: String) -> Failure {
    Failure {
        message,
        blocked: false,
    }
}
