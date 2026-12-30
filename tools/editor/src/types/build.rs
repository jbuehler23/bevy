//! Builds the project with the types export turned on and reads cargo's messages.

use alloc::fmt;
use bevy::platform::collections::HashSet;
use serde::Deserialize;
use std::{
    ffi::OsStr,
    fs,
    io::{self, BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::SystemTime,
};

use super::process::{low_priority, Processes};
use crate::project::{forget_own_build, Project};

/// The feature of Bevy that lets a program describe its types.
const DESCRIBES_TYPES: &str = "schema_export";
/// The feature of Bevy that lets a program start with a scene of the editor.
const TAKES_SCENE: &str = "launch_scene";
/// The feature of Bevy that lets the editor reach a program that it started.
const TAKES_REMOTE: &str = "launch_remote";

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

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)?;
        if let Some(Place { file, line, column }) = &self.place {
            write!(f, " ({file}:{line}:{column})")?;
        }
        write!(f, ": {}", self.details)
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
    /// Where cargo put the program. A later build replaces it.
    pub executable: PathBuf,
    /// When and with how many bytes [`executable`](Self::executable) was written.
    pub written: Option<(SystemTime, u64)>,
    /// A copy of the program that later builds do not replace.
    pub program: PathBuf,
    /// The folders of the dynamic libraries the program may load.
    pub libraries: Vec<PathBuf>,
    /// Whether the program can start with a scene of the editor.
    pub takes_scene: bool,
    /// Whether the program can be paused by the editor.
    pub takes_remote: bool,
}

impl Built {
    /// Whether another build has replaced [`executable`](Self::executable), such as one of the user
    /// without the features that the editor needs.
    pub fn is_replaced(&self) -> bool {
        written(&self.executable) != self.written
    }
}

fn written(file: &Path) -> Option<(SystemTime, u64)> {
    let file = fs::metadata(file).ok()?;
    Some((file.modified().ok()?, file.len()))
}

/// The result of a build, and the packages on disk it was made from.
pub struct BuildResult {
    /// The program, or the errors.
    pub built: Result<Built, Vec<Problem>>,
    /// The folders of the packages that are not downloaded ones.
    pub packages: Vec<PathBuf>,
    /// The feature that cannot be turned on for the project.
    missing: Option<&'static str>,
}

impl BuildResult {
    fn failed(problem: Problem) -> Self {
        Self {
            built: Err(vec![problem]),
            packages: Vec::new(),
            missing: None,
        }
    }

    /// Whether the build failed only because the editor cannot turn on the features it needs.
    pub fn is_unsupported(&self) -> bool {
        self.missing == Some(DESCRIBES_TYPES)
    }
}

/// Builds the program of `project` so that it can describe its types, and so that it can start with a
/// scene and be paused if its Bevy version can do that. Calls `progress` with the finished and total units.
pub fn build(
    project: &Project,
    processes: &Processes,
    progress: impl Fn(u32, u32) + Sync,
) -> BuildResult {
    if project.program.is_some() && project.bevy_dependency.is_none() {
        let message = format!("{} does not depend on Bevy directly", project.name);
        let details = "The editor turns on a feature of Bevy from the command line, which cargo \
            allows only for a dependency in the Cargo.toml of the package itself.";
        return BuildResult {
            missing: Some(DESCRIBES_TYPES),
            ..BuildResult::failed(Problem::new(message, details))
        };
    }
    let mut features = vec![DESCRIBES_TYPES, TAKES_SCENE, TAKES_REMOTE];
    loop {
        let result = build_with(&features, project, processes, &progress);
        match result.missing {
            Some(missing) if missing != DESCRIBES_TYPES => {
                features.retain(|feature| *feature != missing);
            }
            _ => return result,
        }
    }
}

/// Builds the program of `project` without the features the editor needs.
pub fn build_plain(
    project: &Project,
    processes: &Processes,
    progress: impl Fn(u32, u32) + Sync,
) -> BuildResult {
    build_with(&[], project, processes, &progress)
}

fn build_with(
    features: &[&'static str],
    project: &Project,
    processes: &Processes,
    progress: &(impl Fn(u32, u32) + Sync),
) -> BuildResult {
    let Some(program) = &project.program else {
        let message = format!("{} has no program", project.name);
        let details =
            "The editor builds a program of the project to read its types and to play it.";
        return BuildResult::failed(Problem::new(message, details));
    };
    let command = build_command(program, features, project);
    match run(command, features, project, processes, progress) {
        Ok(result) => result,
        Err(error) => BuildResult::failed(Problem::new(format!("Cannot run cargo: {error}"), "")),
    }
}

fn build_command(program: &str, features: &[&str], project: &Project) -> Command {
    let threads = thread::available_parallelism().map_or(1, |threads| threads.get() / 2);
    let mut command = low_priority("cargo");
    forget_own_build(&mut command);
    command
        .current_dir(&project.folder)
        .args(["build", "--message-format", "json", "--bin", program])
        .args(["--jobs", &threads.max(1).to_string()])
        .env("CARGO_TARGET_DIR", &project.target)
        .env("CARGO_TERM_COLOR", "never")
        .env("CARGO_TERM_PROGRESS_WHEN", "always")
        .env("CARGO_TERM_PROGRESS_WIDTH", "80");
    if let Some(bevy) = &project.bevy_dependency {
        for feature in features {
            command.args(["--features", &format!("{bevy}/{feature}")]);
        }
    }
    command
}

fn run(
    mut command: Command,
    features: &[&'static str],
    project: &Project,
    processes: &Processes,
    progress: &(impl Fn(u32, u32) + Sync),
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
    Ok(result(messages, features, status?.success(), &text))
}

#[derive(Default)]
struct Messages {
    problems: Vec<Problem>,
    packages: HashSet<PathBuf>,
    built: Option<Built>,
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
                    messages
                        .libraries
                        .extend(executable.parent().map(Path::to_owned));
                    messages.built = Some(Built {
                        written: written(&executable),
                        program: keep_program(&executable, project),
                        executable,
                        libraries: Vec::new(),
                        takes_scene: false,
                        takes_remote: false,
                    });
                }
            }
            Ok(CargoMessage::BuildScriptExecuted { linked_paths }) => {
                let folders = linked_paths.iter().map(|path| linked_folder(path));
                let built = folders.filter(|folder| folder.starts_with(&project.target));
                messages.libraries.extend(built.map(Path::to_owned));
            }
            _ => {}
        }
    }
    messages
}

/// The folder in a line such as `native=/path` of a build script.
fn linked_folder(path: &str) -> &Path {
    let kinds = ["native", "dependency", "crate", "framework", "all"];
    match path.split_once('=') {
        Some((kind, path)) if kinds.contains(&kind) => Path::new(path),
        _ => Path::new(path),
    }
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

fn result(
    messages: Messages,
    features: &[&'static str],
    success: bool,
    terminal: &str,
) -> BuildResult {
    let packages = messages.packages.into_iter().collect();
    let mut missing = None;
    let built = match messages.built {
        Some(built) if success => Ok(Built {
            libraries: messages.libraries.into_iter().collect(),
            takes_scene: features.contains(&TAKES_SCENE),
            takes_remote: features.contains(&TAKES_REMOTE),
            ..built
        }),
        _ if !messages.problems.is_empty() => {
            let mut seen = HashSet::new();
            let mut problems = messages.problems;
            problems.retain(|problem| seen.insert(problem.clone()));
            Err(problems)
        }
        _ if let Some(feature) = features
            .iter()
            .find(|feature| terminal.contains(&format!("`{feature}`"))) =>
        {
            missing = Some(*feature);
            Err(vec![Problem::new(
                "The project's Bevy version cannot describe its types",
                format!("It has no feature named {feature}. Cargo says:\n{terminal}"),
            )])
        }
        _ => {
            let first = terminal
                .lines()
                .find_map(|line| line.strip_prefix("error: "))
                .unwrap_or("The build ended without a program");
            Err(vec![Problem::new(first, terminal)])
        }
    };
    BuildResult {
        built,
        packages,
        missing,
    }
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
    BuildScriptExecuted {
        linked_paths: Vec<String>,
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
