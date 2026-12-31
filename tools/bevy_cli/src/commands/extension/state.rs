//! Tells in which state a crate from a folder or a repository is. The build script of an editor uses this
//! file too, so that the editor and its extensions can be compared.

use std::{fs, io, path::Path};

/// The place a crate is from, as a hash since it can be private, and its commit or a hash of its files.
/// There is none if the version tells what is in the crate, or if it is a part of the Bevy from `bevy`.
///
/// `source` is where the crate in `folder` is from, as Cargo writes it. A crate in a folder has none.
pub(crate) fn state(
    source: Option<&str>,
    folder: &Path,
    bevy: &str,
) -> io::Result<Option<(String, String)>> {
    let named = |place: &str| blake3::hash(place.as_bytes()).to_string();
    let Some(source) = source else {
        let bevy = Path::new(bevy);
        if folder == bevy || folder.starts_with(bevy.join("crates")) {
            return Ok(None);
        }
        return Ok(Some((named(&folder.display().to_string()), hash(folder)?)));
    };
    let Some(repository) = source.strip_prefix("git+") else {
        return Ok(None);
    };
    if repository.starts_with(bevy) && bevy.contains('#') {
        return Ok(None);
    }
    let (place, commit) = repository.rsplit_once('#').unwrap_or((repository, ""));
    let (url, reference) = place.split_once('?').unwrap_or((place, ""));
    let place = format!("{}?{reference}", plain_url(url));
    Ok(Some((named(&place), commit.to_owned())))
}

/// The part of a URL that is the same for all forms that Cargo takes for one repository.
pub(crate) fn plain_url(url: &str) -> String {
    let url = url.split(['?', '#']).next().unwrap_or_default();
    let url = url.to_lowercase();
    let url = url.trim_end_matches('/');
    url.strip_suffix(".git").unwrap_or(url).to_owned()
}

/// Hashes the files in a folder, without those that Git and Cargo write.
fn hash(folder: &Path) -> io::Result<String> {
    let mut hasher = blake3::Hasher::new();
    let mut waiting = vec![(String::new(), folder.to_owned())];
    let mut files = Vec::new();
    while let Some((name, path)) = waiting.pop() {
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            let part = entry.file_name();
            let name = format!("{name}/{}", part.to_string_lossy());
            let path = entry.path();
            if entry.file_type()?.is_dir() {
                if part != ".git" && !path.join("CACHEDIR.TAG").exists() {
                    waiting.push((name, path));
                }
            } else {
                files.push((name, path));
            }
        }
    }
    files.sort();
    for (name, path) in files {
        let bytes = if path.is_dir() {
            fs::read_link(&path)?.into_os_string().into_encoded_bytes()
        } else {
            fs::read(&path).or_else(|error| match error.kind() {
                io::ErrorKind::NotFound => Ok(Vec::new()),
                _ => Err(error),
            })?
        };
        for part in [name.as_bytes(), &bytes] {
            hasher.update(&(part.len() as u64).to_le_bytes());
            hasher.update(part);
        }
    }
    Ok(hasher.finalize().to_string())
}
