//! Runs the program of the project as a process of its own.

use alloc::sync::Arc;
use std::{
    io,
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex, PoisonError,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use super::output::Output;
use crate::types::{hide_console, Group};

const LOOK_INTERVAL: Duration = Duration::from_millis(20);
/// How long to wait for the last output after the game has ended.
const OUTPUT_LIMIT: Duration = Duration::from_secs(1);

/// How a game ended.
#[derive(Clone, Copy, Debug)]
pub struct Ended {
    /// The exit code or signal, if the system tells it.
    pub status: Option<ExitStatus>,
    /// Whether it was stopped by [`Game::stop`].
    pub is_stopped: bool,
    /// Whether it did not end when it was asked to.
    pub is_killed: bool,
}

/// A running game. Dropping it ends the game and everything the game started.
pub struct Game {
    /// The id of the process.
    pub id: u32,
    stop: Arc<AtomicBool>,
    ended: Arc<Mutex<Option<Ended>>>,
    thread: Option<JoinHandle<()>>,
}

impl Game {
    /// Starts `command` and reads what it prints into `output`. If it is stopped it has the time
    /// `patience` to end by itself.
    pub fn start(
        mut command: Command,
        output: &Arc<Output>,
        patience: Duration,
    ) -> io::Result<Self> {
        hide_console(&mut command);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let (mut child, group) = Group::spawn(&mut command)?;
        let id = child.id();
        let stdout = child.stdout.take().map(|stream| output.read(stream));
        let stderr = child.stderr.take().map(|stream| output.read(stream));
        let stop = Arc::new(AtomicBool::new(false));
        let ended = Arc::new(Mutex::new(None));
        let thread = thread::spawn({
            let stop = Arc::clone(&stop);
            let ended = Arc::clone(&ended);
            move || {
                let result = wait(&mut child, &group, &stop, patience);
                drop(group);
                let started = Instant::now();
                for reader in stdout.iter().chain(&stderr) {
                    while !reader.is_finished() && started.elapsed() < OUTPUT_LIMIT {
                        thread::sleep(Duration::from_millis(1));
                    }
                }
                *ended.lock().unwrap_or_else(PoisonError::into_inner) = Some(result);
            }
        });
        Ok(Self {
            id,
            stop,
            ended,
            thread: Some(thread),
        })
    }

    /// Asks the game to end, and ends it if it does not.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    /// How the game ended, or `None` while it runs.
    pub fn ended(&self) -> Option<Ended> {
        *self.ended.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for Game {
    fn drop(&mut self) {
        self.stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Waits until the game has ended, and then ends what it has left behind.
fn wait(child: &mut Child, group: &Group, stop: &AtomicBool, patience: Duration) -> Ended {
    let mut asked: Option<Instant> = None;
    let mut is_asked_again = false;
    let mut is_killed = false;
    let status = loop {
        match child.try_wait() {
            Ok(None) => {}
            Ok(status) => break status,
            Err(_) => break None,
        }
        match asked {
            None if stop.load(Ordering::Relaxed) => {
                group.ask_to_end(false);
                asked = Some(Instant::now());
            }
            Some(asked) if asked.elapsed() > patience / 2 && !is_asked_again => {
                is_asked_again = true;
                group.ask_to_end(true);
            }
            Some(asked) if asked.elapsed() > patience && !is_killed => {
                is_killed = true;
                group.end();
                let _ = child.kill();
            }
            _ => thread::sleep(LOOK_INTERVAL),
        }
    };
    group.end();
    Ended {
        status,
        is_stopped: asked.is_some(),
        is_killed,
    }
}
