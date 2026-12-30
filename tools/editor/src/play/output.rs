//! Keeps what the game prints.

use alloc::{collections::VecDeque, sync::Arc};
use std::{
    io::{BufRead, BufReader, Read},
    mem,
    sync::{Mutex, MutexGuard, PoisonError},
    thread::{self, JoinHandle},
};

/// The most lines that are kept.
pub const MOST_LINES: usize = 5000;
/// The most bytes in a line. A longer one is split.
const LONGEST_LINE: u64 = 4096;

/// How a line is marked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Level {
    #[default]
    Plain,
    Warning,
    Error,
    /// A line of the editor.
    Note,
}

/// A line of the output.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub text: Arc<str>,
    pub level: Level,
}

/// The last lines of the output, written by the threads that read from the game.
#[derive(Default)]
pub struct Output(Mutex<Lines>);

/// The lines of an [`Output`].
#[derive(Default)]
pub struct Lines {
    pub kept: VecDeque<Line>,
    /// The number of the first kept line. Every line since the start of the editor has its own.
    pub dropped: usize,
    /// Grows with every change.
    pub revision: u64,
}

impl Output {
    /// The lines, which cannot change until the guard is dropped.
    pub fn lines(&self) -> MutexGuard<'_, Lines> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Adds a line, and drops the first one if there are too many.
    pub fn push(&self, text: impl Into<Arc<str>>, level: Level) {
        let mut lines = self.lines();
        lines.kept.push_back(Line {
            text: text.into(),
            level,
        });
        if lines.kept.len() > MOST_LINES {
            lines.kept.pop_front();
            lines.dropped += 1;
        }
        lines.revision += 1;
    }

    /// Adds a line of the editor.
    pub fn note(&self, text: impl Into<Arc<str>>) {
        self.push(text, Level::Note);
    }

    /// Removes all lines.
    pub fn clear(&self) {
        let mut lines = self.lines();
        lines.dropped += lines.kept.len();
        lines.kept.clear();
        lines.revision += 1;
    }

    /// The last `count` lines the game printed.
    pub fn tail(&self, count: usize) -> String {
        let lines = self.lines();
        let printed = lines.kept.iter().filter(|line| line.level != Level::Note);
        let mut last = printed.rev().take(count).collect::<Vec<_>>();
        last.reverse();
        let last = last.iter().map(|line| &*line.text);
        last.collect::<Vec<_>>().join("\n")
    }

    /// Reads `stream` to its end on a thread of its own.
    pub fn read(self: &Arc<Self>, stream: impl Read + Send + 'static) -> JoinHandle<()> {
        let output = Arc::clone(self);
        thread::spawn(move || {
            let mut stream = BufReader::new(stream);
            let mut levels = Levels::default();
            let mut bytes = Vec::new();
            while let Ok(1..) = stream
                .by_ref()
                .take(LONGEST_LINE)
                .read_until(b'\n', &mut bytes)
            {
                let text = plain_text(&String::from_utf8_lossy(&bytes));
                let level = levels.of(&text);
                output.push(text, level);
                bytes.clear();
            }
        })
    }
}

/// Finds the level of each line of a stream. Lines that belong to an error or a warning are marked like
/// it.
#[derive(Default)]
struct Levels {
    last: Level,
    is_after_panic: bool,
}

impl Levels {
    fn of(&mut self, line: &str) -> Level {
        let is_message = mem::replace(&mut self.is_after_panic, line.contains(" panicked at "));
        if self.is_after_panic || is_message {
            self.last = Level::Error;
        } else if !line.starts_with(' ') {
            self.last = own_level(line);
        }
        self.last
    }
}

/// The level that a line names at its start, as Bevy's log and many programs do.
fn own_level(line: &str) -> Level {
    let word = |word: &str| word.trim_matches(['[', ']', ':']).to_owned();
    match line.split(' ').next().map(word).as_deref() {
        Some("error" | "Error") => return Level::Error,
        Some("warning" | "Warning") => return Level::Warning,
        _ => {}
    }
    let mut words = line.split_whitespace().take(3).map(word);
    let level = words.find_map(|word| match word.as_str() {
        "ERROR" => Some(Level::Error),
        "WARN" | "WARNING" => Some(Level::Warning),
        "INFO" | "DEBUG" | "TRACE" => Some(Level::Plain),
        _ => None,
    });
    level.unwrap_or_default()
}

/// Removes line ends, color codes and other control characters.
fn plain_text(line: &str) -> String {
    let mut text = String::with_capacity(line.len());
    let mut characters = line.trim_end_matches(['\r', '\n']).chars();
    while let Some(character) = characters.next() {
        match character {
            '\u{1b}' => {
                if characters.next() == Some('[') {
                    characters.find(|end| ('@'..='~').contains(end));
                }
            }
            '\t' => text.push_str("    "),
            character if character.is_control() => {}
            character => text.push(character),
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Vec<(String, Level)> {
        let output = Arc::new(Output::default());
        let text = text.as_bytes().to_vec();
        output.read(std::io::Cursor::new(text)).join().unwrap();
        let lines = output.lines();
        let kept = lines.kept.iter();
        kept.map(|line| (line.text.to_string(), line.level))
            .collect()
    }

    #[test]
    fn errors_and_warnings_are_marked_with_the_lines_that_belong_to_them() {
        let lines = read(
            "2026-01-01T10:00:00.000000Z  INFO game: an error is not here\n\
            \u{1b}[2m2026-01-01T10:00:00Z\u{1b}[0m \u{1b}[33m WARN\u{1b}[0m game: low\r\n\
            2026-01-01T10:00:00Z ERROR game: broken\n   at here\nfine\n\
            thread 'main' (7) panicked at src/main.rs:2:5:\nno door\nnote: run with\n",
        );
        let levels = lines.iter().map(|(_, level)| *level).collect::<Vec<_>>();
        use Level::*;
        assert_eq!(
            levels,
            [Plain, Warning, Error, Error, Plain, Error, Error, Plain]
        );
        assert_eq!(lines[1].0, "2026-01-01T10:00:00Z  WARN game: low");
    }

    #[test]
    fn only_the_last_lines_are_kept_and_a_long_line_is_split() {
        let text = (0..MOST_LINES + 10)
            .map(|line| format!("line {line}\n"))
            .collect::<String>();
        let lines = read(&text);
        assert_eq!(lines.len(), MOST_LINES);
        assert_eq!(lines[0].0, "line 10");

        let lines = read(&"x".repeat(LONGEST_LINE as usize + 1));
        assert_eq!(lines.len(), 2);
    }
}
