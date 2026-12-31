use std::{
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    process::Command,
};

/// The parts of Bevy's folder that are compiled into programs.
const PARTS: [&str; 3] = ["Cargo.toml", "crates", "src"];

/// Which source of Bevy a crate is built from.
#[derive(Default, Debug, PartialEq)]
pub struct Source {
    pub commit: Option<String>,
    /// A hash of the files that differ from the commit, or of all files without a commit.
    pub changes: Option<String>,
    /// What has to be watched to notice a change.
    pub watched: Vec<PathBuf>,
}

/// Reads the source around `package`, the folder of a crate in Bevy's `crates` folder. It has neither a
/// commit nor changes when nothing tells which source that is.
pub fn read(package: &Path) -> Source {
    if let Ok(info) = fs::read_to_string(package.join(".cargo_vcs_info.json")) {
        return Source {
            commit: published_commit(&info),
            ..Source::default()
        };
    }
    let Some(root) = package.ancestors().nth(2).filter(|root| is_bevy(root)) else {
        return Source::default();
    };
    let mut watched: Vec<_> = PARTS.iter().map(|part| root.join(part)).collect();
    let tracked = git(root, &["ls-files", "--error-unmatch", "Cargo.toml"]).is_some();
    let commit = git(root, &["rev-parse", "HEAD"]).filter(|_| tracked);
    let commit = commit.map(|commit| commit.trim().to_owned());
    let changed = if commit.is_some() {
        if let Some(log) = git(root, &["rev-parse", "--git-path", "logs/HEAD"]) {
            watched.push(root.join(log.trim()));
        }
        changed_files(root).expect("git lists the changed files")
    } else {
        let mut files = Vec::new();
        for part in PARTS {
            all_files(root, &root.join(part), &mut files);
        }
        files
    };
    Source {
        commit,
        changes: (!changed.is_empty()).then(|| hash(root, changed)),
        watched,
    }
}

/// The commit that `cargo publish` stores in the package, unless it had other changes.
fn published_commit(info: &str) -> Option<String> {
    let dense: String = info.split_whitespace().collect();
    if dense.contains("\"dirty\":true") {
        return None;
    }
    let (_, rest) = info.split_once("\"sha1\"")?;
    rest.split('"').nth(1).map(str::to_owned)
}

fn is_bevy(root: &Path) -> bool {
    fs::read_to_string(root.join("Cargo.toml"))
        .is_ok_and(|manifest| manifest.lines().any(|line| line == "name = \"bevy\""))
}

fn git(root: &Path, arguments: &[&str]) -> Option<String> {
    let mut command = Command::new("git");
    for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"] {
        command.env_remove(name);
    }
    let output = command.arg("-C").arg(root).args(arguments).output().ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    output.status.success().then_some(text)
}

fn changed_files(root: &Path) -> Option<Vec<String>> {
    let with_parts = |arguments: &[&'static str]| [arguments, &["--"], &PARTS].concat();
    let changed = git(
        root,
        &with_parts(&["diff", "--name-only", "--no-relative", "-z", "HEAD"]),
    )?;
    let new = git(
        root,
        &with_parts(&["ls-files", "--others", "--exclude-standard", "-z"]),
    )?;
    let files = changed.split('\0').chain(new.split('\0'));
    let files = files.filter(|file| !file.is_empty());
    Some(files.map(str::to_owned).collect())
}

fn all_files(root: &Path, path: &Path, files: &mut Vec<String>) {
    if let Ok(entries) = fs::read_dir(path) {
        for entry in entries.flatten() {
            all_files(root, &entry.path(), files);
        }
    } else if let Ok(file) = path.strip_prefix(root) {
        files.push(file.to_string_lossy().replace('\\', "/"));
    }
}

fn hash(root: &Path, mut files: Vec<String>) -> String {
    files.sort();
    files.dedup();
    let mut hasher = DefaultHasher::new();
    for file in files {
        fs::read(root.join(&file)).ok().hash(&mut hasher);
        file.hash(&mut hasher);
    }
    format!("{:016x}", hasher.finish())
}
