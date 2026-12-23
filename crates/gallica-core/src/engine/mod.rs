//! Executes commands against the SDK and reports events.

mod query;
mod run;

use rust_i18n::t;
use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use gallica::{Ark, Client, Error as SdkError};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::format;
use crate::job::{self, JobFile};
use crate::library::{self, LibraryError};
use crate::log::LogLevel;
use crate::messages::{Command, Event, Failure, Present};
use crate::settings::Settings;
use crate::state::{PlanItem, Resolved};
use query::IssueCache;

/// Sender half of the event channel.
pub type EventSender = mpsc::UnboundedSender<Event>;
/// Receiver half of the event channel.
pub type EventReceiver = mpsc::UnboundedReceiver<Event>;

/// Creates the event channel.
pub fn channel() -> (EventSender, EventReceiver) {
    mpsc::unbounded_channel()
}

/// Runs commands on a tokio runtime and reports through the event channel.
pub struct Engine {
    client: Client,
    tx: EventSender,
    handle: tokio::runtime::Handle,
    pause: watch::Sender<bool>,
    /// The documents the current run leaves out.
    left_out: watch::Sender<HashSet<Ark>>,
    cancel: CancellationToken,
    run: Option<JoinHandle<()>>,
    /// The resolution or the planning in progress.
    query: Option<JoinHandle<()>>,
    /// The catalogue search in progress.
    search: Option<JoinHandle<()>>,
    /// The search in a text in progress.
    text_search: Option<JoinHandle<()>>,
    /// The latest save, which waits for the ones before.
    save: Option<JoinHandle<()>>,
    /// The latest request to the library, which waits for the ones before: a
    /// change is seen by what is asked after it.
    library: Option<JoinHandle<()>>,
    /// Stops the scans of the library.
    stop_scan: CancellationToken,
    issues: IssueCache,
    config_path: Option<PathBuf>,
}

impl Engine {
    /// Builds an engine from the settings. `handle` is the runtime work is
    /// spawned on.
    pub fn new(
        settings: &Settings,
        tx: EventSender,
        handle: tokio::runtime::Handle,
    ) -> Result<Engine, SdkError> {
        let hook_tx = tx.clone();
        let client = settings
            .client_builder()?
            .on_quota_wait(move |class, wait| {
                let _ = hook_tx.send(Event::QuotaWait { class, wait });
            })
            .build()?;
        Ok(Engine::with_client(client, tx, handle))
    }

    /// Builds an engine on a client that exists, such as the one of another
    /// engine: both then count against the same quotas.
    pub fn with_client(client: Client, tx: EventSender, handle: tokio::runtime::Handle) -> Engine {
        Engine {
            client,
            tx,
            handle,
            pause: watch::channel(false).0,
            left_out: watch::Sender::default(),
            cancel: CancellationToken::new(),
            run: None,
            query: None,
            search: None,
            text_search: None,
            save: None,
            library: None,
            stop_scan: CancellationToken::new(),
            issues: IssueCache::default(),
            config_path: None,
        }
    }

    /// Saves settings to this file instead of the platform config file.
    pub fn with_config_path(mut self, path: Option<PathBuf>) -> Engine {
        self.config_path = path;
        self
    }

    /// The SDK client.
    pub fn client(&self) -> &Client {
        &self.client
    }

    /// Executes one command. Never blocks.
    pub fn execute(&mut self, command: Command) {
        match command {
            Command::Resolve { request, input } => {
                // Resolving again is how to see the issues added since.
                self.issues.clear();
                let (client, issues) = (self.client.clone(), self.issues.clone());
                self.query(async move {
                    let result = query::resolve(&client, &issues, &input)
                        .await
                        .map_err(failure);
                    Event::Resolved { request, result }
                });
            }
            Command::BuildPlan {
                request,
                resolved,
                settings,
            } => {
                let (client, issues) = (self.client.clone(), self.issues.clone());
                let tx = self.tx.clone();
                self.query(async move {
                    let result = query::build_plan(&client, &issues, &tx, &resolved, &settings)
                        .await
                        .map_err(failure);
                    let present = match &result {
                        Ok(plan) => present(resolved, plan.items.clone(), settings).await,
                        Err(_) => Present::default(),
                    };
                    Event::Planned {
                        request,
                        result,
                        present,
                    }
                });
            }
            Command::CheckItems {
                request,
                resolved,
                plan,
                settings,
            } => self.query(async move {
                let present = present(resolved, plan.items.clone(), settings).await;
                Event::ItemsChecked { request, present }
            }),
            Command::StartRun {
                resolved,
                plan,
                settings,
                only,
                left_out,
            } => {
                if let Some(previous) = self.run.take() {
                    previous.abort();
                }
                self.cancel = CancellationToken::new();
                let _ = self.pause.send(false);
                self.left_out.send_replace(left_out);
                let run = run::Run {
                    client: self.client.clone(),
                    tx: self.tx.clone(),
                    pause: self.pause.subscribe(),
                    left_out: self.left_out.subscribe(),
                    cancel: self.cancel.clone(),
                    resolved,
                    plan,
                    settings,
                };
                self.run = Some(self.handle.spawn(run.execute(only)));
            }
            Command::LeaveOut(left_out) => {
                self.left_out.send_replace(left_out);
            }
            Command::Pause => {
                let _ = self.pause.send(true);
            }
            Command::Resume => {
                let _ = self.pause.send(false);
            }
            Command::Cancel => self.cancel_run(),
            Command::OpenJob { request, path } => self.query(async move {
                let result = tokio::task::spawn_blocking(move || open_job(&path))
                    .await
                    .unwrap_or_else(|e| Err(e.to_string()));
                Event::JobLoaded { request, result }
            }),
            Command::Search { request, search } => {
                let client = self.client.clone();
                let answer = async move {
                    let result = query::search(&client, &search).await;
                    Event::Searched { request, result }
                };
                let task = self.answer(answer);
                replace(&mut self.search, task);
            }
            Command::SearchText { request, search } => {
                let client = self.client.clone();
                let answer = async move {
                    let result = query::search_text(&client, &search).await;
                    Event::TextSearched { request, result }
                };
                let task = self.answer(answer);
                replace(&mut self.text_search, task);
            }
            Command::ScanLibrary { request, root } => {
                let (tx, stop) = (self.tx.clone(), self.stop_scan.clone());
                self.handle.spawn(async move {
                    let progress = tx.clone();
                    let result = tokio::task::spawn_blocking(move || {
                        library::scan(
                            &root,
                            || stop.is_cancelled(),
                            |p| {
                                let _ = progress.send(Event::LibraryScanning {
                                    request,
                                    progress: p,
                                });
                            },
                        )
                    });
                    let result = library_result(result).await;
                    let _ = tx.send(Event::LibraryScanned { request, result });
                });
            }
            Command::Library {
                request,
                root,
                what,
            } => {
                let previous = self.library.take();
                let answer = async move {
                    if let Some(previous) = previous {
                        let _ = previous.await;
                    }
                    let result = tokio::task::spawn_blocking(move || library::run(&root, what));
                    Event::LibraryAnswered {
                        request,
                        result: library_result(result).await,
                    }
                };
                self.library = Some(self.answer(answer));
            }
            Command::SetUserAgent(user_agent) => match self.client.with_user_agent(&user_agent) {
                Ok(client) => self.client = client,
                Err(e) => {
                    let message = t!("The contact address cannot be sent: %{error}", error = e);
                    let _ = self
                        .tx
                        .send(Event::Log(LogLevel::Error, message.into_owned()));
                }
            },
            Command::SaveSettings(settings) => self.save(settings),
            Command::Quit => {
                self.cancel_run();
                self.stop_query();
                self.stop_scan.cancel();
                for search in [self.search.take(), self.text_search.take()] {
                    search.inspect(JoinHandle::abort);
                }
            }
        }
    }

    /// `true` while a run task is alive.
    pub fn is_running(&self) -> bool {
        self.run.as_ref().is_some_and(|h| !h.is_finished())
    }

    /// Waits for the settings and the changes of the library to be written.
    /// To call before the runtime stops, which would drop a save not started
    /// yet.
    pub async fn finish_saves(&mut self) {
        for save in [self.save.take(), self.library.take()]
            .into_iter()
            .flatten()
        {
            let _ = save.await;
        }
    }

    fn cancel_run(&self) {
        self.cancel.cancel();
        let _ = self.pause.send(false);
    }

    /// Spawns the only resolution or planning: the answer to the one before
    /// would be ignored, so its requests are not worth making.
    fn query(&mut self, answer: impl Future<Output = Event> + Send + 'static) {
        self.stop_query();
        self.query = Some(self.answer(answer));
    }

    /// Spawns work whose outcome is one event.
    fn answer(&self, answer: impl Future<Output = Event> + Send + 'static) -> JoinHandle<()> {
        let tx = self.tx.clone();
        self.handle.spawn(async move {
            let _ = tx.send(answer.await);
        })
    }

    fn stop_query(&mut self) {
        if let Some(previous) = self.query.take() {
            previous.abort();
        }
    }

    fn save(&mut self, settings: Settings) {
        let tx = self.tx.clone();
        let path = self.config_path.clone();
        let previous = self.save.take();
        self.save = Some(self.handle.spawn(async move {
            if let Some(previous) = previous {
                let _ = previous.await;
            }
            let result = tokio::task::spawn_blocking(move || match path {
                Some(p) => settings.save_to(&p),
                None => settings.save().map(|_| ()),
            })
            .await;
            let error = match result {
                Ok(Ok(())) => return,
                Ok(Err(e)) => e.to_string(),
                Err(e) => e.to_string(),
            };
            let _ = tx.send(Event::Log(
                LogLevel::Warn,
                t!("Settings not saved: %{error}", error = error).into_owned(),
            ));
        }));
    }
}

/// The outcome of work on the library, done on a thread of its own.
async fn library_result<T>(work: JoinHandle<Result<T, LibraryError>>) -> Result<T, Failure> {
    let message = match work.await {
        Ok(Ok(value)) => return Ok(value),
        Ok(Err(e)) => e.to_string(),
        Err(e) => e.to_string(),
    };
    Err(Failure {
        message,
        blocked: false,
    })
}

/// Puts `task` in `slot` and stops the one it held: its answer would be
/// ignored, so its requests are not worth making.
fn replace(slot: &mut Option<JoinHandle<()>>, task: JoinHandle<()>) {
    if let Some(previous) = slot.replace(task) {
        previous.abort();
    }
}

fn open_job(path: &std::path::Path) -> Result<Box<JobFile>, String> {
    let job: JobFile = job::read_json(path).map_err(|e| e.to_string())?;
    if job.version != job::JOB_VERSION {
        return Err(t!(
            "unsupported job file version %{version}",
            version = job.version
        )
        .into_owned());
    }
    Ok(Box::new(job))
}

/// `true` for a hard refusal: the gateway denying access, or the bot
/// challenge of `gallica.bnf.fr` on the addresses that remain there.
pub fn is_blocked(e: &SdkError) -> bool {
    e.status() == Some(403)
}

fn blocked() -> String {
    t!(
        "The BnF refused the request (HTTP 403): access is denied to this client, which is not a quota (those answer 429 and are waited out). Nothing more can be downloaded until the BnF allows it."
    )
    .into_owned()
}

fn retry_later(wait: Duration) -> String {
    t!(
        "The BnF asks to wait %{time} before any other request. Start again after that: the download resumes where it stopped.",
        time = format::duration(wait)
    )
    .into_owned()
}

pub(crate) fn failure(e: SdkError) -> Failure {
    Failure {
        blocked: is_blocked(&e),
        message: e.to_string(),
    }
}
/// The items a run would skip, looked up beside the async tasks.
async fn present(resolved: Resolved, items: Vec<PlanItem>, settings: Settings) -> Present {
    tokio::task::spawn_blocking(move || run::present(&resolved, &items, &settings))
        .await
        .unwrap_or_default()
}
