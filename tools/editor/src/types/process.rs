//! Child processes that end together with everything they started.

use bevy::log::warn;
use std::{
    io::{self, Write},
    process::{Child, Command, Stdio},
    sync::{Mutex, PoisonError},
};

/// A child process with everything it starts. All of it ends when the editor is gone, however that
/// ended.
pub struct Group {
    /// The id of the process group, or of the child on Windows.
    id: u32,
    /// A small process that ends the group once its input closes. On Unix it leads the group, so that
    /// the system does not give the id to another one while this exists.
    guard: Option<Child>,
}

impl Group {
    /// Starts `command` in a group of its own.
    pub fn spawn(command: &mut Command) -> io::Result<(Child, Self)> {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            let mut group = Self { id: 0, guard: None };
            group.guard = guard("sh", &["-c", "trap '' INT; read -r done || kill -s KILL 0"]);
            let leader = group.guard.as_ref().map(Child::id);
            let child = command.process_group(leader.unwrap_or(0) as i32).spawn()?;
            group.id = leader.unwrap_or(child.id());
            Ok((child, group))
        }
        #[cfg(not(unix))]
        {
            let child = command.spawn()?;
            let id = child.id();
            let script = format!("set /p done= & if not defined done taskkill /T /F /PID {id}");
            let guard = guard("cmd", &["/D", "/C", &script]);
            Ok((child, Self { id, guard }))
        }
    }

    /// Asks the child and everything it started to end by itself. An urgent request also reaches a
    /// program that was started with interrupts ignored.
    pub fn ask_to_end(&self, is_urgent: bool) {
        #[cfg(unix)]
        {
            let signal = if is_urgent { "-TERM" } else { "-INT" };
            run("kill", &[signal, "--", &format!("-{}", self.id)]);
        }
        #[cfg(not(unix))]
        if !is_urgent {
            run("taskkill", &["/T", "/PID", &self.id.to_string()]);
        }
    }

    /// Ends the child and everything it started.
    pub fn end(&self) {
        #[cfg(unix)]
        run("kill", &["-KILL", "--", &format!("-{}", self.id)]);
        #[cfg(not(unix))]
        run("taskkill", &["/T", "/F", "/PID", &self.id.to_string()]);
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        if let Some(mut guard) = self.guard.take() {
            if let Some(mut input) = guard.stdin.take() {
                let _ = input.write_all(b"done\n");
            }
            let _ = guard.wait();
        }
    }
}

fn guard(program: &str, arguments: &[&str]) -> Option<Child> {
    let mut command = Command::new(program);
    hide_console(&mut command);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    command
        .args(arguments)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .inspect_err(|error| warn!("programs go on if the editor crashes: {error}"))
        .ok()
}

/// Starts the worker's child processes one at a time and ends the running one when the editor
/// closes.
#[derive(Default)]
pub struct Processes(Mutex<State>);

#[derive(Default)]
struct State {
    stopped: bool,
    running: Option<Group>,
}

impl Processes {
    /// Starts `command` at a low priority, in a process group of its own.
    pub fn spawn(&self, mut command: Command) -> io::Result<Child> {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if state.stopped {
            return Err(io::Error::other("the editor is closing"));
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x4000;
            command.creation_flags(BELOW_NORMAL_PRIORITY_CLASS);
        }
        let (child, group) = Group::spawn(&mut command)?;
        state.running = Some(group);
        Ok(child)
    }

    /// Records that the child started last has been waited for.
    pub fn finished(&self) {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        state.running = None;
    }

    /// Ends the running child and everything it started.
    pub fn end_running(&self) {
        let state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(running) = &state.running {
            running.end();
        }
    }

    /// Ends the running child and everything it started, and starts no other.
    pub fn stop(&self) {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        state.stopped = true;
        if let Some(running) = &state.running {
            running.end();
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_child_ends_when_the_editor_is_gone() {
        let processes = Processes::default();
        let mut command = low_priority("sleep");
        command.arg("60");
        let mut child = processes.spawn(command).unwrap();
        assert!(child.try_wait().unwrap().is_none());
        let mut state = processes.0.lock().unwrap();
        let group = state.running.as_mut().unwrap();
        drop(group.guard.as_mut().unwrap().stdin.take());
        assert!(!child.wait().unwrap().success());
    }

    #[test]
    fn a_child_that_goes_on_when_it_is_asked_to_end_is_still_guarded() {
        let mut command = Command::new("sh");
        command.args(["-c", "trap '' INT; echo ready; while :; do sleep 0.1; done"]);
        let (mut child, mut group) = Group::spawn(command.stdout(Stdio::piped())).unwrap();
        let mut ready = [0; 5];
        io::Read::read_exact(child.stdout.as_mut().unwrap(), &mut ready).unwrap();
        group.ask_to_end(false);
        std::thread::sleep(std::time::Duration::from_millis(200));
        let guard = group.guard.as_mut().unwrap();
        assert!(guard.try_wait().unwrap().is_none());
        drop(guard.stdin.take());
        assert!(!child.wait().unwrap().success());
    }

    #[test]
    fn what_a_child_left_behind_goes_on_when_the_group_is_let_go() {
        let mut command = Command::new("sh");
        command.args(["-c", "sleep 60 > /dev/null & echo $!"]);
        let (child, group) = Group::spawn(command.stdout(Stdio::piped())).unwrap();
        let left = String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap();
        drop(group);
        let kill = |signal| Command::new("kill").args([signal, left.trim()]).status();
        assert!(kill("-0").unwrap().success());
        assert!(kill("-KILL").unwrap().success());
    }
}
