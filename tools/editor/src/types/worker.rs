//! The thread that builds the project, asks it for its types and watches its source files.

use alloc::sync::Arc;
use bevy::{prelude::Resource, remote::schemas::index::SchemaRegistry};
use std::{
    path::PathBuf,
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
    build::{build, build_plain, Built, Problem},
    process::Processes,
    watch::{Snapshot, Sources},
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
    /// The program to play, built from the current source files.
    Program(Built),
    /// The program to play cannot be built.
    NoProgram,
}

/// What the editor asked the worker to do.
#[derive(Default)]
struct Requests {
    /// Build even if no file changed.
    build: AtomicBool,
    /// Report the program to play once it is up to date.
    program: AtomicBool,
    /// Whether the running build is only for playing.
    is_only_for_playing: AtomicBool,
    /// Whether that build was ended.
    is_canceled: AtomicBool,
}

/// Runs the worker thread. Dropping it ends the running build and the thread.
#[derive(Resource)]
pub struct Worker {
    reports: Mutex<Receiver<Report>>,
    processes: Arc<Processes>,
    requests: Arc<Requests>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    /// Starts building `project`.
    pub fn start(project: Project) -> Self {
        let (sender, reports) = channel();
        let processes = Arc::new(Processes::default());
        let requests = Arc::new(Requests::default());
        requests.build.store(true, Ordering::Relaxed);
        let thread = thread::spawn({
            let processes = Arc::clone(&processes);
            let requests = Arc::clone(&requests);
            move || work(&project, &processes, &requests, &sender)
        });
        Self {
            reports: Mutex::new(reports),
            processes,
            requests,
            thread: Some(thread),
        }
    }

    /// Builds the project again even if no file changed.
    pub fn build_again(&self) {
        self.requests.build.store(true, Ordering::Relaxed);
        self.wake();
    }

    /// Asks for the program to play, as [`Report::Program`] or [`Report::NoProgram`]. It is built first
    /// if a source file changed.
    pub fn request_program(&self) {
        self.requests.program.store(true, Ordering::Relaxed);
        self.wake();
    }

    /// Takes back [`request_program`](Self::request_program). A build that the types need goes on.
    pub fn cancel_program(&self) {
        self.requests.program.store(false, Ordering::Relaxed);
        if self.requests.is_only_for_playing.load(Ordering::Relaxed) {
            self.requests.is_canceled.store(true, Ordering::Relaxed);
            self.processes.end_running();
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

    fn wake(&self) {
        if let Some(thread) = &self.thread {
            thread.thread().unpark();
        }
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

fn work(project: &Project, processes: &Processes, requests: &Requests, reports: &Sender<Report>) {
    if let Ok(types) = read_answer(&kept_answer(project)) {
        let _ = reports.send(Report::Kept(types));
    }
    let mut sources = Sources::new(project);
    let mut built = sources.snapshot();
    let mut last_look = built.clone();
    let mut program: Option<Built> = None;
    while !processes.is_stopped() {
        let look = sources.snapshot();
        let is_awaited = requests.program.load(Ordering::Relaxed);
        let changed = look != built && (is_awaited || look == last_look);
        last_look = look;
        let is_missing = is_awaited && program.as_ref().is_none_or(Built::is_replaced);
        if !requests.build.swap(false, Ordering::Relaxed) && !changed && !is_missing {
            match &program {
                Some(program) if requests.program.swap(false, Ordering::Relaxed) => {
                    let _ = reports.send(Report::Program(program.clone()));
                }
                _ => thread::park_timeout(LOOK_INTERVAL),
            }
            continue;
        }
        built = last_look.clone();
        let mut worker = Building {
            project,
            processes,
            requests,
            reports,
            sources: &mut sources,
            built: &mut built,
        };
        program = worker.build_and_ask();
    }
}

struct Building<'a> {
    project: &'a Project,
    processes: &'a Processes,
    requests: &'a Requests,
    reports: &'a Sender<Report>,
    sources: &'a mut Sources,
    /// The source files the program is built from.
    built: &'a mut Snapshot,
}

impl Building<'_> {
    /// Builds the program, reports it if it is awaited, and reports its types.
    fn build_and_ask(&mut self) -> Option<Built> {
        self.report(Report::Building);
        let started = Instant::now();
        let progress = |finished, total| self.report(Report::Progress(finished, total));
        let result = build(self.project, self.processes, progress);
        let build = started.elapsed();
        let is_unsupported = result.is_unsupported();
        self.watch(result.packages);
        let program = match result.built {
            Ok(program) => program,
            Err(problems) if is_unsupported => return self.build_to_play(problems),
            Err(problems) => {
                self.report(Report::Failed(problems));
                self.report_no_program();
                return None;
            }
        };
        if self.answer_request(&program) {
            self.report(Report::Asking);
            let started = Instant::now();
            let mut is_current = true;
            let answer = ask(self.project, &program, self.processes, ANSWER_LIMIT, || {
                is_current = self.answer_request(&program);
                is_current
            });
            if is_current {
                self.report(match answer {
                    Ok(types) => Report::Types {
                        types,
                        build,
                        answer: started.elapsed(),
                    },
                    Err(problem) => Report::Failed(vec![problem]),
                });
                return Some(program);
            }
        }
        self.requests.build.store(true, Ordering::Relaxed);
        None
    }

    /// Builds a program that cannot describe its types, if one is awaited. `problems` say why it
    /// cannot.
    fn build_to_play(&mut self, problems: Vec<Problem>) -> Option<Built> {
        if !self.requests.program.load(Ordering::Relaxed) {
            self.report(Report::Failed(problems));
            return None;
        }
        let requests = self.requests;
        requests.is_canceled.store(false, Ordering::Relaxed);
        requests.is_only_for_playing.store(true, Ordering::Relaxed);
        let progress = |finished, total| self.report(Report::Progress(finished, total));
        let result = build_plain(self.project, self.processes, progress);
        requests.is_only_for_playing.store(false, Ordering::Relaxed);
        self.watch(result.packages);
        let is_awaited = requests.program.load(Ordering::Relaxed);
        let is_canceled = requests.is_canceled.load(Ordering::Relaxed);
        match result.built {
            Err(problems) if is_awaited && !is_canceled => {
                self.report(Report::Failed(problems));
                self.report_no_program();
                None
            }
            built => {
                self.report(Report::Failed(problems));
                built.ok()
            }
        }
    }

    /// Reports `program` if it is awaited. Returns `false` if it is awaited but older than the source
    /// files.
    fn answer_request(&self, program: &Built) -> bool {
        if !self.requests.program.load(Ordering::Relaxed) {
            return true;
        }
        if self.sources.snapshot() != *self.built {
            return false;
        }
        if self.requests.program.swap(false, Ordering::Relaxed) {
            self.report(Report::Program(program.clone()));
        }
        true
    }

    /// Reports that there is no program, unless the source files have changed since.
    fn report_no_program(&self) {
        if self.sources.snapshot() == *self.built
            && self.requests.program.swap(false, Ordering::Relaxed)
        {
            self.report(Report::NoProgram);
        }
    }

    /// Watches the files of `packages` from now on. The build may have changed the lock file.
    fn watch(&mut self, packages: Vec<PathBuf>) {
        if !packages.is_empty() {
            let known = self.sources.snapshot();
            self.sources.add_packages(packages);
            for (file, state) in self.sources.snapshot() {
                if !known.contains_key(&file) {
                    self.built.insert(file, state);
                }
            }
        }
        let lock_file = self.project.lock_file();
        match self.sources.snapshot().remove(&lock_file) {
            Some(state) => self.built.insert(lock_file, state),
            None => self.built.remove(&lock_file),
        };
    }

    fn report(&self, report: Report) {
        let _ = self.reports.send(report);
    }
}
