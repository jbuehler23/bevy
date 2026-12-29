//! Runs the program of the project as a process of its own.

use alloc::sync::Arc;
use bevy::log::warn;
use std::{
    io::{self, Write},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex, PoisonError,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use super::output::Output;
use crate::types::{ask_to_end, end, hide_console};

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
        own_group(&mut command);
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let id = child.id();
        let guard = Guard::new(id)
            .inspect_err(|error| warn!("the game goes on if the editor crashes: {error}"))
            .ok();
        let stdout = child.stdout.take().map(|stream| output.read(stream));
        let stderr = child.stderr.take().map(|stream| output.read(stream));
        let stop = Arc::new(AtomicBool::new(false));
        let ended = Arc::new(Mutex::new(None));
        let thread = thread::spawn({
            let stop = Arc::clone(&stop);
            let ended = Arc::clone(&ended);
            move || {
                let result = wait(&mut child, &stop, patience);
                drop(guard);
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
fn wait(child: &mut Child, stop: &AtomicBool, patience: Duration) -> Ended {
    let mut asked: Option<Instant> = None;
    let mut is_killed = false;
    let status = loop {
        match child.try_wait() {
            Ok(None) => {}
            Ok(status) => break status,
            Err(_) => break None,
        }
        match asked {
            None if stop.load(Ordering::Relaxed) => {
                asked = Some(Instant::now());
                ask_to_end(child.id());
            }
            Some(asked) if asked.elapsed() > patience && !is_killed => {
                is_killed = true;
                end(child.id());
                let _ = child.kill();
            }
            _ => thread::sleep(LOOK_INTERVAL),
        }
    };
    end(child.id());
    Ended {
        status,
        is_stopped: asked.is_some(),
        is_killed,
    }
}

fn own_group(command: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(not(unix))]
    let _ = command;
}

/// A small process that ends the game when the editor is gone. Its input closes when the editor ends
/// in any way.
struct Guard(Child);

impl Guard {
    fn new(game: u32) -> io::Result<Self> {
        let mut command = if cfg!(windows) {
            let mut command = Command::new("cmd");
            let script = format!("set /p done= & if not defined done taskkill /T /F /PID {game}");
            command.args(["/D", "/C", &script]);
            command
        } else {
            let mut command = Command::new("sh");
            let script = format!("read -r done || kill -KILL -- -{game}");
            command.args(["-c", &script]);
            command
        };
        hide_console(&mut command);
        own_group(&mut command);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(Self)
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        if let Some(mut input) = self.0.stdin.take() {
            let _ = input.write_all(b"done\n");
        }
        let _ = self.0.wait();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn the_game_ends_when_the_editor_is_gone() {
        let mut command = Command::new("sleep");
        own_group(&mut command);
        let mut game = command.arg("60").spawn().unwrap();
        let mut guard = Guard::new(game.id()).unwrap();
        assert!(game.try_wait().unwrap().is_none());
        drop(guard.0.stdin.take());
        assert!(!game.wait().unwrap().success());
    }
}
