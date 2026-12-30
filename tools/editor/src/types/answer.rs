//! Asks a built program for its types.

use alloc::sync::Arc;
use bevy::{
    remote::{
        builtin_methods::BrpJsonSchemaResponse,
        schemas::{export::SCHEMA_EXPORT_VAR, index::SchemaRegistry},
    },
    scene::{ASSET_OVERLAY_VAR, LAUNCH_SCENE_VAR},
};
use std::{
    env, fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Mutex, PoisonError},
    thread,
    time::{Duration, Instant},
};

use super::{
    build::{Built, Problem},
    process::Processes,
};
use crate::project::{forget_own_build, Project};

const KEPT_OUTPUT: usize = 8 * 1024;

/// The file the last good answer of `project` is kept in.
pub fn kept_answer(project: &Project) -> PathBuf {
    project.editor_files().join("types.json")
}

/// Reads an answer from a file.
pub fn read_answer(path: &Path) -> io::Result<SchemaRegistry> {
    let answer: BrpJsonSchemaResponse = serde_json::from_slice(&fs::read(path)?)?;
    Ok(SchemaRegistry::from_schemas(answer.schema))
}

/// A command that runs `program` as `cargo run` does. `program` is the one of `built` or a copy.
pub fn program_command(project: &Project, built: &Built, program: &Path) -> Command {
    let mut command = Command::new(program);
    forget_own_build(&mut command);
    command
        .current_dir(&project.folder)
        .env("CARGO_MANIFEST_DIR", &project.folder);
    for variable in [SCHEMA_EXPORT_VAR, LAUNCH_SCENE_VAR, ASSET_OVERLAY_VAR] {
        command.env_remove(variable);
    }
    add_library_folders(&mut command, project, &built.libraries);
    command
}

/// Runs the program with the export turned on, reads its answer and keeps it in
/// [`kept_answer`]. The program is ended after `limit`, or when `is_wanted` returns `false`.
pub fn ask(
    project: &Project,
    built: &Built,
    processes: &Processes,
    limit: Duration,
    is_wanted: impl FnMut() -> bool,
) -> Result<SchemaRegistry, Problem> {
    let command = program_command(project, built, &built.program);
    let answer = project
        .editor_files()
        .join(format!("answer-{}.json", std::process::id()));
    let types = ask_command(command, &answer, processes, limit, is_wanted);
    if types.is_ok() {
        let _ = fs::rename(&answer, kept_answer(project));
    } else {
        let _ = fs::remove_file(&answer);
    }
    types
}

fn ask_command(
    mut command: Command,
    answer: &Path,
    processes: &Processes,
    limit: Duration,
    mut is_wanted: impl FnMut() -> bool,
) -> Result<SchemaRegistry, Problem> {
    let _ = fs::remove_file(answer);
    command
        .env(SCHEMA_EXPORT_VAR, answer)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = processes.spawn(command).map_err(|error| {
        Problem::new(format!("The project's program does not start: {error}"), "")
    })?;
    let output = Arc::new(Mutex::new(Vec::new()));
    keep_output(child.stdout.take(), &output);
    keep_output(child.stderr.take(), &output);

    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if started.elapsed() < limit && is_wanted() => {
                thread::sleep(Duration::from_millis(10));
            }
            _ => {
                processes.end_running();
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    processes.finished();

    let said = || {
        thread::sleep(Duration::from_millis(50));
        let output = output.lock().unwrap_or_else(PoisonError::into_inner);
        match output.is_empty() {
            true => "The program printed nothing.".to_owned(),
            false => format!(
                "The program printed:\n{}",
                String::from_utf8_lossy(&output).trim_end()
            ),
        }
    };
    let Some(status) = status else {
        let message = format!(
            "The project's program did not describe its types within {} seconds",
            limit.as_secs_f32()
        );
        return Err(Problem::new(message, said()));
    };
    if !answer.exists() {
        let message =
            format!("The project's program ended without describing its types ({status})");
        let details = format!(
            "The types are written when the app starts to run, and only by an app with \
            DefaultPlugins, MinimalPlugins or SchemaExportPlugin.\n{}",
            said()
        );
        return Err(Problem::new(message, details));
    }
    read_answer(answer).map_err(|error| {
        let message = format!("The types the project's program wrote cannot be read: {error}");
        Problem::new(message, said())
    })
}

/// Reads `stream` to its end on a thread of its own and keeps the last part of it.
fn keep_output(stream: Option<impl Read + Send + 'static>, kept: &Arc<Mutex<Vec<u8>>>) {
    let Some(mut stream) = stream else {
        return;
    };
    let kept = Arc::clone(kept);
    thread::spawn(move || {
        let mut buffer = [0; 1024];
        while let Ok(count @ 1..) = stream.read(&mut buffer) {
            let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
            kept.extend_from_slice(&buffer[..count]);
            let extra = kept.len().saturating_sub(KEPT_OUTPUT);
            kept.drain(..extra);
        }
    });
}

/// Lets a program that links Bevy dynamically find its libraries, as `cargo run` does.
fn add_library_folders(command: &mut Command, project: &Project, libraries: &[PathBuf]) {
    if libraries.is_empty() {
        return;
    }
    let variable = if cfg!(windows) {
        "PATH"
    } else if cfg!(target_os = "macos") {
        "DYLD_FALLBACK_LIBRARY_PATH"
    } else {
        "LD_LIBRARY_PATH"
    };
    let mut rustc = Command::new("rustc");
    forget_own_build(&mut rustc);
    let toolchain = rustc
        .current_dir(&project.folder)
        .args(["--print", "target-libdir"])
        .output()
        .ok()
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|folder| PathBuf::from(folder.trim()));
    let existing = env::var_os(variable).unwrap_or_default();
    let folders = libraries
        .iter()
        .cloned()
        .chain(toolchain)
        .chain(env::split_paths(&existing));
    if let Ok(folders) = env::join_paths(folders) {
        command.env(variable, folders);
    }
}
