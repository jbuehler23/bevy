//! Builds the project with the types export turned on and reads cargo's messages.

use bevy::platform::collections::HashSet;
use serde::Deserialize;
use std::{
    ffi::OsStr,
    fs,
    io::{self, BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
};

use super::process::{low_priority, Processes};
use crate::project::{forget_own_build, Project};

/// The feature of Bevy that lets a program describe its types.
const FEATURE: &str = "schema_export";

/// An error to show in the Problems panel.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Problem {
    /// What is wrong, in one line.
    pub message: String,
    /// Where it is, when it is in a file.
    pub place: Option<Place>,
    /// The full text of the compiler or of the program.
    pub details: String,
}

impl Problem {
    /// A problem that is not in a file.
    pub fn new(message: impl Into<String>, details: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            place: None,
            details: details.into(),
        }
    }
}

/// A position in a source file.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Place {
    /// The file, relative to the workspace when it is part of it.
    pub file: String,
    /// The line, counted from 1.
    pub line: u32,
    /// The column, counted from 1.
    pub column: u32,
}

/// What a successful build left behind.
#[derive(Clone, Debug, PartialEq)]
pub struct Built {
    /// A copy of the program that later builds do not replace.
    pub program: PathBuf,
    /// The folders of the dynamic libraries the program may load.
    pub libraries: Vec<PathBuf>,
}

/// The result of a build, and the packages on disk it was made from.
pub struct BuildResult {
    /// The program, or the errors.
    pub built: Result<Built, Vec<Problem>>,
    /// The folders of the packages that are not downloaded ones.
    pub packages: Vec<PathBuf>,
}

/// Builds the program of `project`. Calls `progress` with the finished and total units.
pub fn build(
    project: &Project,
    processes: &Processes,
    progress: impl Fn(u32, u32) + Send,
) -> BuildResult {
    let failed = |problem| BuildResult {
        built: Err(vec![problem]),
        packages: Vec::new(),
    };
    let command = match build_command(project) {
        Ok(command) => command,
        Err(problem) => return failed(problem),
    };
    match run(command, project, processes, progress) {
        Ok(result) => result,
        Err(error) => failed(Problem::new(format!("Cannot run cargo: {error}"), "")),
    }
}

fn build_command(project: &Project) -> Result<Command, Problem> {
    let Some(program) = &project.program else {
        let message = format!(
            "{} has no program that can describe its types",
            project.name
        );
        return Err(Problem::new(message, ""));
    };
    let Some(bevy) = &project.bevy_dependency else {
        let message = format!("{} does not depend on Bevy directly", project.name);
        let details = "The editor turns on a feature of Bevy from the command line, which cargo \
            allows only for a dependency in the Cargo.toml of the package itself.";
        return Err(Problem::new(message, details));
    };
    let threads = thread::available_parallelism().map_or(1, |threads| threads.get() / 2);
    let mut command = low_priority("cargo");
    forget_own_build(&mut command);
    command
        .current_dir(&project.folder)
        .args(["build", "--message-format", "json", "--bin", program])
        .args(["--features", &format!("{bevy}/{FEATURE}")])
        .args(["--jobs", &threads.max(1).to_string()])
        .env("CARGO_TARGET_DIR", &project.target)
        .env("CARGO_TERM_COLOR", "never")
        .env("CARGO_TERM_PROGRESS_WHEN", "always")
        .env("CARGO_TERM_PROGRESS_WIDTH", "80");
    Ok(command)
}

fn run(
    mut command: Command,
    project: &Project,
    processes: &Processes,
    progress: impl Fn(u32, u32) + Send,
) -> io::Result<BuildResult> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = processes.spawn(command)?;
    let stdout = child.stdout.take().ok_or(io::ErrorKind::BrokenPipe)?;
    let stderr = child.stderr.take().ok_or(io::ErrorKind::BrokenPipe)?;
    let (messages, text) = thread::scope(|scope| {
        let text = scope.spawn(move || read_terminal(stderr, progress));
        let messages = read_messages(BufReader::new(stdout), project);
        (messages, text.join().unwrap_or_default())
    });
    let status = child.wait();
    processes.finished();
    Ok(result(messages, status?.success(), &text))
}

#[derive(Default)]
struct Messages {
    problems: Vec<Problem>,
    packages: HashSet<PathBuf>,
    program: Option<PathBuf>,
    libraries: HashSet<PathBuf>,
}

fn read_messages(output: impl BufRead, project: &Project) -> Messages {
    let mut messages = Messages::default();
    for line in output.lines().map_while(Result::ok) {
        match serde_json::from_str(&line) {
            Ok(CargoMessage::CompilerMessage { message }) => {
                messages.problems.extend(problem(message));
            }
            Ok(CargoMessage::CompilerArtifact {
                package_id,
                manifest_path,
                target,
                filenames,
                executable,
            }) => {
                if package_id.starts_with("path+")
                    && let Some(folder) = manifest_path.parent()
                {
                    messages.packages.insert(folder.to_owned());
                }
                if target.kind.iter().any(|kind| kind == "dylib") {
                    let folders = filenames.iter().filter_map(|file| file.parent());
                    messages.libraries.extend(folders.map(Path::to_owned));
                }
                if let Some(executable) = executable
                    && target.kind.iter().any(|kind| kind == "bin")
                    && Some(&target.name) == project.program.as_ref()
                {
                    messages.program = Some(keep_program(&executable, project));
                }
            }
            _ => {}
        }
    }
    messages
}

/// Links the program into the editor's folder while cargo still holds its lock, so that a build of
/// the user cannot replace it before it is asked.
fn keep_program(executable: &Path, project: &Project) -> PathBuf {
    let folder = project.editor_files();
    let kept = folder.join(executable.file_name().unwrap_or(OsStr::new("program")));
    let _ = fs::create_dir_all(&folder);
    let _ = fs::remove_file(&kept);
    match fs::hard_link(executable, &kept).or_else(|_| fs::copy(executable, &kept).map(drop)) {
        Ok(()) => kept,
        Err(_) => executable.to_owned(),
    }
}

fn result(messages: Messages, success: bool, terminal: &str) -> BuildResult {
    let packages = messages.packages.into_iter().collect();
    let built = match messages.program {
        Some(program) if success => Ok(Built {
            program,
            libraries: messages.libraries.into_iter().collect(),
        }),
        _ if !messages.problems.is_empty() => {
            let mut seen = HashSet::new();
            let mut problems = messages.problems;
            problems.retain(|problem| seen.insert(problem.clone()));
            Err(problems)
        }
        _ if terminal.contains(FEATURE) => Err(vec![Problem::new(
            "The project's Bevy version cannot describe its types",
            format!("It has no feature named {FEATURE}. Cargo says:\n{terminal}"),
        )]),
        _ => {
            let first = terminal
                .lines()
                .find_map(|line| line.strip_prefix("error: "))
                .unwrap_or("The build ended without a program");
            Err(vec![Problem::new(first, terminal)])
        }
    };
    BuildResult { built, packages }
}

fn problem(message: CompilerMessage) -> Option<Problem> {
    if !message.level.starts_with("error") {
        return None;
    }
    let place = message
        .spans
        .iter()
        .find(|span| span.is_primary)
        .map(|span| Place {
            file: span.file_name.clone(),
            line: span.line_start,
            column: span.column_start,
        });
    if place.is_none() && message.message.starts_with("aborting due to") {
        return None;
    }
    let text = match message.code {
        Some(code) => format!("{} [{}]", message.message, code.code),
        None => message.message,
    };
    Some(Problem {
        message: text,
        place,
        details: message.rendered.unwrap_or_default(),
    })
}

/// Reports the progress bars in cargo's terminal output and returns the other lines.
fn read_terminal(output: impl Read, progress: impl Fn(u32, u32)) -> String {
    let mut output = BufReader::new(output);
    let mut text = String::new();
    let mut line = Vec::new();
    loop {
        let (used, ended) = match output.fill_buf() {
            Ok([]) | Err(_) => break,
            Ok(buffer) => match buffer.iter().position(|byte| matches!(byte, b'\r' | b'\n')) {
                Some(end) => {
                    line.extend_from_slice(&buffer[..end]);
                    (end + 1, true)
                }
                None => {
                    line.extend_from_slice(buffer);
                    (buffer.len(), false)
                }
            },
        };
        output.consume(used);
        if ended {
            add_line(&line, &mut text, &progress);
            line.clear();
        }
    }
    add_line(&line, &mut text, &progress);
    text
}

fn add_line(line: &[u8], text: &mut String, progress: &impl Fn(u32, u32)) {
    let line = String::from_utf8_lossy(line);
    let line = line.trim_start_matches("\u{1b}[K").trim_end();
    if let Some((finished, total)) = units(line) {
        progress(finished, total);
    } else if !line.trim().is_empty() {
        text.push_str(line);
        text.push('\n');
    }
}

/// The finished and total units in a progress bar such as `Building [==>  ] 12/345: bevy_ecs`.
fn units(line: &str) -> Option<(u32, u32)> {
    let (_, counts) = line
        .trim_start()
        .strip_prefix("Building [")?
        .split_once(']')?;
    let (finished, rest) = counts.trim_start().split_once('/')?;
    let total = rest.split(|c: char| !c.is_ascii_digit()).next()?;
    Some((finished.parse().ok()?, total.parse().ok()?))
}

#[derive(Deserialize)]
#[serde(tag = "reason", rename_all = "kebab-case")]
enum CargoMessage {
    CompilerMessage {
        message: CompilerMessage,
    },
    CompilerArtifact {
        package_id: String,
        manifest_path: PathBuf,
        target: ArtifactTarget,
        filenames: Vec<PathBuf>,
        executable: Option<PathBuf>,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct ArtifactTarget {
    kind: Vec<String>,
    name: String,
}

#[derive(Deserialize)]
struct CompilerMessage {
    message: String,
    code: Option<ErrorCode>,
    level: String,
    spans: Vec<Span>,
    rendered: Option<String>,
}

#[derive(Deserialize)]
struct ErrorCode {
    code: String,
}

#[derive(Deserialize)]
struct Span {
    file_name: String,
    line_start: u32,
    column_start: u32,
    is_primary: bool,
}
