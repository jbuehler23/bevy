//! Child processes that end together with everything they started.

use std::{
    io,
    process::{Child, Command, Stdio},
    sync::{Mutex, PoisonError},
};

/// Starts the worker's child processes one at a time and ends the running one when the editor
/// closes.
#[derive(Default)]
pub struct Processes(Mutex<State>);

#[derive(Default)]
struct State {
    stopped: bool,
    running: Option<u32>,
}

impl Processes {
    /// Starts `command` at a low priority, in a process group of its own.
    pub fn spawn(&self, mut command: Command) -> io::Result<Child> {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if state.stopped {
            return Err(io::Error::other("the editor is closing"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x4000;
            command.creation_flags(BELOW_NORMAL_PRIORITY_CLASS);
        }
        let child = command.spawn()?;
        state.running = Some(child.id());
        Ok(child)
    }

    /// Records that the child started last has been waited for.
    pub fn finished(&self) {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        state.running = None;
    }

    /// Ends the running child and everything it started.
    pub fn end_running(&self) {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(running) = state.running.take() {
            end(running);
        }
    }

    /// Ends the running child and everything it started, and starts no other.
    pub fn stop(&self) {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        state.stopped = true;
        if let Some(running) = state.running.take() {
            end(running);
        }
    }

    /// Whether [`stop`](Self::stop) was called.
    pub fn is_stopped(&self) -> bool {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .stopped
    }
}

/// Ends the process group that `leader` leads.
pub fn end(leader: u32) {
    #[cfg(unix)]
    run("kill", &["-KILL", "--", &format!("-{leader}")]);
    #[cfg(not(unix))]
    run("taskkill", &["/T", "/F", "/PID", &leader.to_string()]);
}

/// Asks the process group that `leader` leads to end by itself.
pub fn ask_to_end(leader: u32) {
    #[cfg(unix)]
    run("kill", &["-INT", "--", &format!("-{leader}")]);
    #[cfg(not(unix))]
    run("taskkill", &["/T", "/PID", &leader.to_string()]);
}

fn run(program: &str, arguments: &[&str]) {
    let mut command = Command::new(program);
    hide_console(&mut command);
    let _ = command
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Keeps Windows from opening a console window for `command`.
pub fn hide_console(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = command;
}

/// A command that runs `program` at a low priority.
pub fn low_priority(program: &str) -> Command {
    if cfg!(unix) {
        let mut command = Command::new("nice");
        command.args(["-n", "10", program]);
        command
    } else {
        Command::new(program)
    }
}
