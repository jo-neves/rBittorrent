//! The interface's copy of everything the user has, and its way to change it.

use crate::core::{Downloads, Labels, News, Settings, Torrent};
use anyhow::Result;
use async_channel::{Receiver, Sender, bounded};
use gpui_kit::{
    App, Context, Entity, SharedString, Task, Window,
    component::{WindowExt, notification::Notification},
    prelude::*,
};
use parking_lot::Mutex;
use std::{
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

/// How long closing waits for jobs, for example if a disk stops responding.
const JOBS_DEADLINE: Duration = Duration::from_secs(10);

/// Enough for a burst. Problems also go to the torrent's log, so a lost one can still be found.
const WAITING_PROBLEMS: usize = 100;

/// Carries news from the engine's threads to the interface.
pub struct Inbox {
    changes: Receiver<()>,
    problems: Receiver<String>,
}

/// Creates an inbox, and the function for `Downloads` that fills it.
pub fn inbox() -> (Inbox, impl Fn(News) + Send + Sync + 'static) {
    // One waiting change is enough: the interface always reads everything.
    let (change, changes) = bounded(1);
    let (found, problems) = bounded(WAITING_PROBLEMS);
    let deliver = move |news| {
        // Both only fail if the inbox is full or the interface is gone.
        match news {
            News::Changed => drop(change.try_send(())),
            News::Problem(problem) => drop(found.try_send(problem)),
        }
    };
    (Inbox { changes, problems }, deliver)
}

/// The jobs that change something, which run one after another. Outlives the window, so that closing
/// can wait for them.
#[derive(Clone, Default)]
pub struct Jobs {
    /// Closes when the last job that was started is done.
    last: Arc<Mutex<Option<Receiver<()>>>>,
}

impl Jobs {
    /// Queues a job. Returns what to drop once it is done, and what closes once it may start.
    pub fn queue(&self) -> (Sender<()>, Option<Receiver<()>>) {
        let (done, last) = bounded(1);
        (done, self.last.lock().replace(last))
    }

    /// Waits until all jobs are done, or until `limit` has passed.
    fn wait(&self, limit: Duration) {
        let Some(last) = self.last.lock().take() else {
            return;
        };
        let deadline = Instant::now() + limit;
        while !last.is_closed() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Waits for changes that the user made right before closing. Otherwise, they would be lost.
    pub fn finish(&self) {
        self.wait(JOBS_DEADLINE);
    }
}

/// Views observe this to redraw when something changed.
pub struct Library {
    downloads: Arc<Downloads>,
    /// Oldest first.
    pub torrents: Vec<Torrent>,
    pub labels: Labels,
    pub settings: Settings,
    jobs: Jobs,
}

impl Library {
    /// Follows `downloads`, and shows its problems in `window`.
    pub fn open(
        downloads: Arc<Downloads>,
        inbox: Inbox,
        jobs: Jobs,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let Inbox { changes, problems } = inbox;
        let library = cx.new(|cx| {
            cx.spawn(async move |library, cx| {
                while changes.recv().await.is_ok() {
                    if library.update(cx, Self::refresh).is_err() {
                        return;
                    }
                }
            })
            .detach();
            Self {
                torrents: downloads.torrents(),
                labels: downloads.labels(),
                settings: downloads.settings(),
                downloads,
                jobs,
            }
        });
        window
            .spawn(cx, async move |cx| {
                while let Ok(problem) = problems.recv().await {
                    let shown = cx.update(|window, cx| show_problem(problem, window, cx));
                    if shown.is_err() {
                        return;
                    }
                }
            })
            .detach();
        library
    }

    /// Only for reading. Changes go through `run`, because they wait for the disk.
    pub fn downloads(&self) -> &Downloads {
        &self.downloads
    }

    /// Finds a torrent. It is missing for a moment after it was removed.
    pub fn torrent(&self, id: i64) -> Option<&Torrent> {
        self.torrents.iter().find(|torrent| torrent.status.id == id)
    }

    /// Runs a job in the background, after all jobs that were started before it.
    pub fn run<T: Send + 'static>(
        &mut self,
        cx: &mut Context<Self>,
        job: impl FnOnce(&Downloads) -> Result<T> + Send + 'static,
    ) -> Task<Result<T>> {
        let (done, previous) = self.jobs.queue();
        let downloads = Arc::clone(&self.downloads);
        cx.background_spawn(async move {
            if let Some(previous) = previous {
                // Nothing is ever sent. This returns once the previous job drops its end.
                let _ = previous.recv().await;
            }
            let result = job(&downloads);
            drop(done);
            result
        })
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.torrents = self.downloads.torrents();
        self.labels = self.downloads.labels();
        self.settings = self.downloads.settings();
        cx.notify();
    }
}

/// Runs a job in the background and shows the user why, if it fails.
pub fn run(
    library: &Entity<Library>,
    window: &mut Window,
    cx: &mut App,
    job: impl FnOnce(&Downloads) -> Result<()> + Send + 'static,
) {
    let job = library.update(cx, |library, cx| library.run(cx, job));
    window
        .spawn(cx, async move |cx| {
            if let Err(error) = job.await {
                tracing::error!("{error:#}");
                // Fails only if the window closed meanwhile.
                let _ = cx.update(|window, cx| show_problem(format!("{error:#}"), window, cx));
            }
        })
        .detach();
}

/// Names the notification of a problem by its text.
struct ProblemNotification;

/// Shows a problem that is already in the log until the user closes it, since it may need something from them.
pub fn show_problem(problem: String, window: &mut Window, cx: &mut App) {
    eprintln!("{}", crate::terminal::printable(&problem));
    let text = SharedString::from(problem);
    // A full disk causes the same problem at every save, which must not pile up.
    let notification = Notification::error(text.clone())
        .id1::<ProblemNotification>(text)
        .autohide(false);
    window.push_notification(notification, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_waits_for_the_last_job() {
        let jobs = Jobs::default();
        let (first, previous) = jobs.queue();
        assert!(previous.is_none());
        let (second, previous) = jobs.queue();
        assert!(!previous.unwrap().is_closed());
        drop(first);
        let job = thread::spawn(move || {
            thread::sleep(Duration::from_millis(50));
            drop(second);
        });

        let start = Instant::now();
        jobs.finish();

        assert!(start.elapsed() >= Duration::from_millis(50));
        job.join().unwrap();
    }

    #[test]
    fn closing_gives_up_on_a_stuck_job() {
        let jobs = Jobs::default();
        let (_stuck, _) = jobs.queue();
        jobs.wait(Duration::from_millis(20));
    }
}
