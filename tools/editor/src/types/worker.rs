//! The thread that builds the project, asks it for its types and watches its source files.

use alloc::sync::Arc;
use bevy::{prelude::Resource, remote::schemas::index::SchemaRegistry};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{channel, Receiver, Sender},
        Mutex, PoisonError,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use super::{
    answer::{ask, kept_answer, read_answer},
    build::{build, Problem},
    process::Processes,
    watch::Sources,
};
use crate::project::Project;

/// How long the program may take to describe its types.
const ANSWER_LIMIT: Duration = Duration::from_secs(30);

/// The time between two looks at the source files. A change is built once two looks in a row find
/// the same files.
const LOOK_INTERVAL: Duration = Duration::from_secs(1);

/// What the worker reports.
pub enum Report {
    /// The answer kept from an earlier run of the editor.
    Kept(SchemaRegistry),
    /// A build started.
    Building,
    /// The finished and total units of the build.
    Progress(u32, u32),
    /// The program was built and is asked for its types.
    Asking,
    /// The types, and how long the build and the answer took.
    Types {
        /// The types of the project.
        types: SchemaRegistry,
        /// The time cargo took.
        build: Duration,
        /// The time the program took.
        answer: Duration,
    },
    /// The build failed or the program gave no answer.
    Failed(Vec<Problem>),
}

/// Runs the worker thread. Dropping it ends the running build and the thread.
#[derive(Resource)]
pub struct Worker {
    reports: Mutex<Receiver<Report>>,
    processes: Arc<Processes>,
    build_again: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    /// Starts building `project`.
    pub fn start(project: Project) -> Self {
        let (sender, reports) = channel();
        let processes = Arc::new(Processes::default());
        let build_again = Arc::new(AtomicBool::new(true));
        let thread = thread::spawn({
            let processes = Arc::clone(&processes);
            let build_again = Arc::clone(&build_again);
            move || work(&project, &processes, &build_again, &sender)
        });
        Self {
            reports: Mutex::new(reports),
            processes,
            build_again,
            thread: Some(thread),
        }
    }

    /// Builds the project again even if no file changed.
    pub fn build_again(&self) {
        self.build_again.store(true, Ordering::Relaxed);
        if let Some(thread) = &self.thread {
            thread.thread().unpark();
        }
    }

    /// The reports since the last call.
    pub fn reports(&self) -> Vec<Report> {
        self.reports
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .try_iter()
            .collect()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.processes.stop();
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}

fn work(
    project: &Project,
    processes: &Processes,
    build_again: &AtomicBool,
    reports: &Sender<Report>,
) {
    if let Ok(types) = read_answer(&kept_answer(project)) {
        let _ = reports.send(Report::Kept(types));
    }
    let lock_file = project.lock_file();
    let mut sources = Sources::new(project);
    let mut built = sources.snapshot();
    let mut last_look = built.clone();
    while !processes.is_stopped() {
        let look = sources.snapshot();
        let changed = look != built && look == last_look;
        last_look = look;
        if !build_again.swap(false, Ordering::Relaxed) && !changed {
            thread::park_timeout(LOOK_INTERVAL);
            continue;
        }
        built = last_look.clone();
        let packages = build_and_ask(project, processes, reports);
        if !packages.is_empty() {
            let known = sources.snapshot();
            sources.add_packages(packages);
            for (file, state) in sources.snapshot() {
                if !known.contains_key(&file) {
                    built.insert(file, state);
                }
            }
        }
        match sources.snapshot().remove(&lock_file) {
            Some(state) => built.insert(lock_file.clone(), state),
            None => built.remove(&lock_file),
        };
    }
}

fn build_and_ask(
    project: &Project,
    processes: &Processes,
    reports: &Sender<Report>,
) -> Vec<std::path::PathBuf> {
    let _ = reports.send(Report::Building);
    let started = Instant::now();
    let progress = reports.clone();
    let result = build(project, processes, move |finished, total| {
        let _ = progress.send(Report::Progress(finished, total));
    });
    let build = started.elapsed();
    let answer = result.built.and_then(|built| {
        let _ = reports.send(Report::Asking);
        let started = Instant::now();
        let types =
            ask(project, &built, processes, ANSWER_LIMIT).map_err(|problem| vec![problem])?;
        Ok((types, started.elapsed()))
    });
    let report = match answer {
        Ok((types, answer)) => Report::Types {
            types,
            build,
            answer,
        },
        Err(problems) => Report::Failed(problems),
    };
    let _ = reports.send(report);
    result.packages
}
