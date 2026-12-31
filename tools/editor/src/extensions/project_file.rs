//! The file in the folder of a project that lists the extensions it uses.

use core::ops::Range;
use std::{
    fs::{self, File},
    io::{self, Read},
    path::PathBuf,
};
use toml::{
    de::{DeTable, DeValue},
    Table,
};

use crate::{
    project::Project,
    scene::files::{is_inside, replace_file},
};

pub const FILE: &str = "bevy_editor.toml";

const TABLE: &str = "extensions";
const VERSION: &str = "version";
const LARGEST: u64 = 1 << 20;
const MOST: usize = 100;

/// The names and versions of the extensions that `project` uses, in the order of its file. A project
/// without the file uses none.
pub fn read(project: &Project) -> Result<Vec<(String, String)>, String> {
    let text = read_text(project)?;
    text.map_or_else(|| Ok(Vec::new()), |text| listed(&text))
}

/// Lists the extension `name` with `version`, or removes it. The rest of the file stays as it is.
pub fn write(project: &Project, name: &str, version: Option<&str>) -> Result<(), String> {
    let old = read_text(project)?;
    let text = old.as_deref().unwrap_or_default();
    let new = match version {
        Some(version) => with(text, name, version)?,
        None => without(text, name)?,
    };
    if new == text {
        return Ok(());
    }
    replace_file(&path(project), &new).map_err(|error| format!("{FILE} cannot be written: {error}"))
}

fn path(project: &Project) -> PathBuf {
    project.folder.join(FILE)
}

fn read_text(project: &Project) -> Result<Option<String>, String> {
    let file = path(project);
    let unreadable = |error: io::Error| format!("{FILE} cannot be read: {error}");
    match file.symlink_metadata() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(unreadable(error)),
        Ok(_) => {}
    }
    if !is_inside(&file, &project.workspace) {
        return Err(format!("{FILE} leads to a file outside of the project"));
    }
    if !fs::metadata(&file).map_err(unreadable)?.is_file() {
        return Err(format!("{FILE} is not a file"));
    }
    let mut text = String::new();
    let opened = File::open(&file).map_err(unreadable)?;
    let read = opened.take(LARGEST + 1).read_to_string(&mut text);
    read.map_err(unreadable)?;
    match text.len() as u64 > LARGEST {
        true => Err(format!("{FILE} is larger than {LARGEST} bytes")),
        false => Ok(Some(text)),
    }
}

/// An extension in the file, and where it is in the text.
#[derive(Debug)]
struct Entry {
    name: String,
    version: String,
    key: Range<usize>,
    value: Range<usize>,
    version_place: Range<usize>,
}

fn mistake(text: &str, error: &toml::de::Error) -> String {
    let start = error.span().map_or(0, |span| span.start);
    let before = text.bytes().take(start);
    let line = 1 + before.filter(|byte| *byte == b'\n').count();
    format!("{FILE} has a mistake in line {line}: {}", error.message())
}

/// The extensions in the order of the text. There are none if it has no table for them.
fn entries(text: &str) -> Result<Option<Vec<Entry>>, String> {
    let document = DeTable::parse(text).map_err(|error| mistake(text, &error))?;
    let Some(item) = document.get_ref().get(TABLE) else {
        return Ok(None);
    };
    let DeValue::Table(table) = item.get_ref() else {
        return Err(format!("{TABLE:?} is not a table in {FILE}"));
    };
    if table.len() > MOST {
        return Err(format!("{FILE} lists more than {MOST} extensions"));
    }
    let entries = table.iter().map(|(key, value)| {
        let name = key.get_ref();
        let version = match value.get_ref() {
            DeValue::Table(entry) => entry.get(VERSION),
            _ => Some(value),
        };
        let version = version.and_then(|version| match version.get_ref() {
            DeValue::String(text) => Some((text.to_string(), version.span())),
            _ => None,
        });
        let (version, version_place) =
            version.ok_or_else(|| format!("{FILE} has no version for {name:?}"))?;
        Ok(Entry {
            name: name.to_string(),
            version,
            key: key.span(),
            value: value.span(),
            version_place,
        })
    });
    let mut entries = entries.collect::<Result<Vec<_>, String>>()?;
    entries.sort_by_key(|entry| entry.key.start);
    Ok(Some(entries))
}

fn listed(text: &str) -> Result<Vec<(String, String)>, String> {
    let entries = entries(text)?.unwrap_or_default().into_iter();
    Ok(entries.map(|entry| (entry.name, entry.version)).collect())
}

/// The end of the lines in `text`.
fn line_end(text: &str) -> &'static str {
    match text.contains("\r\n") {
        true => "\r\n",
        false => "\n",
    }
}

/// Where the line after the one with `place` starts.
fn next_line(text: &str, place: usize) -> usize {
    let end = text[place..].find('\n');
    end.map_or(text.len(), |end| place + end + 1)
}

/// `text` with `new` in the place of `old`.
fn replaced(text: &str, old: Range<usize>, new: &str) -> String {
    [&text[..old.start], new, &text[old.end..]].concat()
}

/// The first of `changes` that makes nothing but the wanted change to what is in `text`.
fn choose(
    text: &str,
    changes: impl IntoIterator<Item = String>,
    change: impl FnOnce(&mut Table),
) -> Result<String, String> {
    let mut wanted: Table = text.parse().map_err(|error| mistake(text, &error))?;
    if let Some(table) = wanted.get_mut(TABLE).and_then(|table| table.as_table_mut()) {
        change(table);
    }
    let is_wanted = |new: &String| {
        let found = new.parse::<Table>().ok();
        found.is_some_and(|mut found| {
            let is_gone = wanted.get(TABLE).and_then(|table| table.as_table());
            if is_gone.is_some_and(Table::is_empty) && !found.contains_key(TABLE) {
                found.insert(TABLE.to_owned(), Table::new().into());
            }
            found == wanted
        })
    };
    changes.into_iter().find(is_wanted).ok_or_else(|| {
        format!(
            "{FILE} lists its extensions in a way that the editor cannot change. Edit it by hand"
        )
    })
}

fn with(text: &str, name: &str, version: &str) -> Result<String, String> {
    let end = line_end(text);
    let quoted = version.replace('\\', "\\\\").replace('"', "\\\"");
    let line = format!("{name} = \"{quoted}\"");
    let old = text.trim_end();
    let gap = if old.is_empty() { "" } else { end };
    let added = format!("{old}{gap}{gap}[{TABLE}]{end}{line}{end}");
    let Some(entries) = entries(text)? else {
        return Ok(added);
    };
    let set = |table: &mut Table| {
        let entry = table.get_mut(name).and_then(|entry| entry.as_table_mut());
        match entry {
            Some(entry) => entry.insert(VERSION.to_owned(), version.into()),
            None => table.insert(name.to_owned(), version.into()),
        };
    };
    if let Some(entry) = entries.iter().find(|entry| entry.name == name) {
        let new = replaced(text, entry.version_place.clone(), &format!("\"{quoted}\""));
        return choose(text, [new], set);
    }
    let insert_line = |place: usize, line: &str| {
        let start = match text[..place].ends_with('\n') {
            true => "",
            false => end,
        };
        replaced(text, place..place, &format!("{start}{line}{end}"))
    };
    let last = entries.iter().map(|entry| entry.value.end).max();
    let after_last = last.into_iter().flat_map(|last| {
        let next = next_line(text, last);
        [
            insert_line(next, &line),
            replaced(text, last..last, &format!(", {line}")),
            insert_line(next, &format!("{TABLE}.{line}")),
        ]
    });
    let is_header = |line: &str| {
        let line = line.trim_start().strip_prefix('[');
        let name = line.and_then(|line| line.split_once(']'));
        name.is_some_and(|(name, _)| name.trim() == TABLE)
    };
    let mut start = 0;
    let after_header = text.split_inclusive('\n').filter_map(|line_of_text| {
        start += line_of_text.len();
        is_header(line_of_text).then(|| insert_line(start, &line))
    });
    let changes: Vec<_> = after_last.chain(after_header).chain([added]).collect();
    choose(text, changes, set)
}

/// Removes an entry with the line it is in. Comments above it stay.
fn without(text: &str, name: &str) -> Result<String, String> {
    let entries = entries(text)?.unwrap_or_default();
    let Some(entry) = entries.iter().find(|entry| entry.name == name) else {
        return Ok(text.to_owned());
    };
    let (key, value) = (&entry.key, &entry.value);
    let line = text[..key.start].rfind('\n').map_or(0, |end| end + 1);
    let next = next_line(text, value.end.max(key.end));
    let mut section = next;
    while section < text.len() && !text[section..].trim_start().starts_with('[') {
        section = next_line(text, section);
    }
    let after = value.end + text[value.end..].find(',').map_or(0, |comma| comma + 1);
    let after = after + text[after..].len() - text[after..].trim_start().len();
    let before = text[..key.start].rfind(',').unwrap_or(key.start);
    let cuts = [
        line..next,
        key.start..after,
        before..value.end,
        line..section,
    ];
    let changes = cuts.into_iter().filter(|cut| cut.start <= cut.end);
    let changes = changes.map(|cut| replaced(text, cut, ""));
    choose(text, changes, |table| _ = table.remove(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::TestFolder;

    fn project() -> (TestFolder, Project) {
        let folder = TestFolder::new();
        let manifest = "[package]\nname = \"game\"\nversion = \"0.1.0\"\nedition = \"2024\"\n";
        folder
            .write("Cargo.toml", manifest)
            .write("src/main.rs", "");
        let project = Project::open(&folder.0).unwrap();
        (folder, project)
    }

    fn text(folder: &TestFolder) -> String {
        fs::read_to_string(folder.0.join(FILE)).unwrap()
    }

    #[test]
    fn there_is_no_file_until_an_extension_is_used() {
        let (folder, project) = project();
        assert_eq!(read(&project), Ok(Vec::new()));
        write(&project, "hello", None).unwrap();
        assert!(!folder.0.join(FILE).exists());
        write(&project, "hello", Some("1.0.0")).unwrap();
        assert_eq!(text(&folder), "[extensions]\nhello = \"1.0.0\"\n");
        assert_eq!(read(&project), Ok(vec![("hello".into(), "1.0.0".into())]));
    }

    #[test]
    fn comments_and_unknown_content_stay() {
        const TEXT: &str = "# Ours\n\n[other]\nkey = [1, 2] # two\n\n\
            # Tools for levels\n[extensions]\n# first\nzed = \"0.1.0\" # keep\n\n# second\n\
            hello = \"1.0.0\" # new soon\n# third\nlast = { version = \"3.0.0\", odd = true }\n\
            \n[more]\n# end\n";
        for end in ["\n", "\r\n"] {
            let old = TEXT.replace('\n', end);
            let (folder, project) = project();
            folder.write(FILE, &old);
            write(&project, "hello", Some("1.1.0")).unwrap();
            write(&project, "last", Some("3.1.0")).unwrap();
            let changed = old
                .replace("\"1.0.0\"", "\"1.1.0\"")
                .replace("\"3.0.0\"", "\"3.1.0\"");
            assert_eq!(text(&folder), changed);
            write(&project, "hello", None).unwrap();
            let line = format!("hello = \"1.1.0\" # new soon{end}");
            assert_eq!(text(&folder), changed.replace(&line, ""));
            write(&project, "added", Some("1.0.0")).unwrap();
            let names: Vec<_> = read(&project)
                .unwrap()
                .into_iter()
                .map(|used| used.0)
                .collect();
            assert_eq!(names, ["zed", "last", "added"]);
            assert_eq!(
                text(&folder).matches('\n').count(),
                text(&folder).matches(end).count()
            );
            for line in changed.lines().filter(|line| line.contains('#')) {
                let is_kept = text(&folder).lines().any(|kept| kept == line);
                assert_eq!(is_kept, !line.contains("new soon"), "{line}");
            }
        }
    }

    #[test]
    fn a_table_is_added_after_everything_else() {
        let (folder, project) = project();
        folder.write(FILE, "key = 1\n# the end");
        write(&project, "hello", Some("1.0.0")).unwrap();
        let expected = "key = 1\n# the end\n\n[extensions]\nhello = \"1.0.0\"\n";
        assert_eq!(text(&folder), expected);
    }

    #[test]
    fn other_ways_to_write_the_table_can_be_changed() {
        for old in [
            "extensions = { hello = \"1.0.0\", b = \"2.0.0\" }\n",
            "extensions.hello = \"1.0.0\"\nextensions.b = \"2.0.0\"\n",
            "[extensions.hello]\nversion = \"1.0.0\"\n[extensions.b]\nversion = \"2.0.0\"\n",
        ] {
            let (folder, project) = project();
            folder.write(FILE, old);
            write(&project, "hello", Some("1.1.0")).unwrap();
            assert_eq!(read(&project).unwrap()[0].1, "1.1.0");
            write(&project, "hello", None).unwrap();
            assert_eq!(read(&project), Ok(vec![("b".into(), "2.0.0".into())]));
            write(&project, "added", Some("3.0.0")).unwrap();
            let names = read(&project).unwrap().into_iter().map(|used| used.0);
            assert_eq!(names.collect::<Vec<_>>(), ["b", "added"]);
            write(&project, "b", None).unwrap();
            write(&project, "added", None).unwrap();
            assert_eq!(read(&project), Ok(Vec::new()));
        }
    }

    #[test]
    fn a_table_that_is_empty_or_ends_without_a_line_break_gets_an_entry() {
        for (old, new) in [
            (
                "[extensions] # none\n\n[more]\nkey = 1\n",
                "[extensions] # none\nhello = \"1.0.0\"\n\n[more]\nkey = 1\n",
            ),
            ("[extensions]", "[extensions]\nhello = \"1.0.0\"\n"),
            (
                "[extensions]\nb = \"2.0.0\"",
                "[extensions]\nb = \"2.0.0\"\nhello = \"1.0.0\"\n",
            ),
        ] {
            let (folder, project) = project();
            folder.write(FILE, old);
            write(&project, "hello", Some("1.0.0")).unwrap();
            assert_eq!(text(&folder), new);
        }
    }

    #[test]
    fn a_table_that_cannot_be_changed_is_left_alone() {
        let old = "extensions = {}\n";
        let (folder, project) = project();
        folder.write(FILE, old);
        let error = write(&project, "hello", Some("1.0.0")).unwrap_err();
        assert!(error.contains("by hand"), "{error}");
        assert_eq!(text(&folder), old);
    }

    #[test]
    fn a_damaged_file_is_not_written() {
        for (old, why) in [
            ("a = 1\n[extensions\n", "mistake in line 2"),
            ("extensions = 1\n", "is not a table"),
            ("[extensions]\nhello = 1\n", "no version for \"hello\""),
        ] {
            let (folder, project) = project();
            folder.write(FILE, old);
            for result in [
                read(&project).map(|_| ()),
                write(&project, "b", Some("1.0.0")),
                write(&project, "hello", None),
            ] {
                let error = result.unwrap_err();
                assert!(error.contains(why), "{error}");
            }
            assert_eq!(text(&folder), old);
        }
        let many: String = (0..101).map(|name| format!("a{name} = \"1\"\n")).collect();
        let error = listed(&format!("[extensions]\n{many}")).unwrap_err();
        assert!(error.contains("more than 100"), "{error}");
    }

    #[test]
    #[cfg(unix)]
    fn a_link_out_of_the_project_is_neither_read_nor_written() {
        use std::os::unix::fs::symlink;
        let (folder, project) = project();
        let other = TestFolder::new();
        other.write("own.toml", "key = 1\n");
        for target in [other.0.join("own.toml"), "/dev/zero".into()] {
            symlink(&target, folder.0.join(FILE)).unwrap();
            assert!(read(&project).is_err());
            assert!(write(&project, "hello", Some("1.0.0")).is_err());
            fs::remove_file(folder.0.join(FILE)).unwrap();
        }
        assert_eq!(
            fs::read_to_string(other.0.join("own.toml")).unwrap(),
            "key = 1\n"
        );

        folder.write("shared.toml", "# shared\n");
        symlink("shared.toml", folder.0.join(FILE)).unwrap();
        write(&project, "hello", Some("1.0.0")).unwrap();
        assert!(folder.0.join(FILE).is_symlink());
        assert!(text(&folder).starts_with("# shared\n"));
    }
}
