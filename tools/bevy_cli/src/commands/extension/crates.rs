//! Compares the crates that an extension and the editor share.
//!
//! The names in a compiled library depend on the versions and features of all crates below it. An
//! extension finds the functions of the editor's Bevy library only when Bevy and everything below it are
//! the same for both.

use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use core::fmt;

use anyhow::Context;

/// The arguments for `cargo tree` that write what [`Crates::parse`] reads. The editor uses the same.
pub(super) const TREE: [&str; 6] = [
    "--edges", "no-dev", "--prefix", "depth", "--format", "{p}\t{f}",
];

/// The arguments for `cargo tree` that write what [`Causes::parse`] reads.
pub(super) const TREE_WITH_FEATURES: [&str; 6] = [
    "--edges",
    "no-dev,features",
    "--prefix",
    "depth",
    "--format",
    "{p}\t{f}",
];

/// The lines of a tree, each with the lines below it.
type Tree<'a> = BTreeMap<&'a str, BTreeSet<&'a str>>;

fn tree(text: &str) -> anyhow::Result<Tree<'_>> {
    let mut tree = Tree::new();
    let mut above: Vec<&str> = Vec::new();
    for line in text.lines().filter(|line| !line.is_empty()) {
        let start = line.trim_start_matches(|digit: char| digit.is_ascii_digit());
        let depth: usize = line[..line.len() - start.len()].parse().with_context(|| {
            format!("Cargo wrote an unknown line in the list of crates: {line}")
        })?;
        let name = start.strip_suffix(" (*)").unwrap_or(start);
        above.truncate(depth);
        if let Some(parent) = above.last() {
            tree.entry(parent).or_default().insert(name);
        }
        tree.entry(name).or_default();
        above.push(name);
    }
    Ok(tree)
}

/// A crate, as Cargo writes it: `name v1.0.0 (source)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Crate<'a>(&'a str);

impl<'a> Crate<'a> {
    fn of_line(line: &'a str) -> Self {
        Self(line.split_once('\t').map_or(line, |(package, _)| package))
    }

    pub(super) fn name(self) -> &'a str {
        self.0.split(' ').next().unwrap_or_default()
    }

    pub(super) fn version(self) -> &'a str {
        let version = self.0.split(' ').nth(1).unwrap_or_default();
        version.strip_prefix('v').unwrap_or(version)
    }

    /// The folder or repository it is from, unless that is crates.io.
    pub(super) fn source(self) -> Option<&'a str> {
        let (_, rest) = self.0.split_once(" v")?;
        let (_, rest) = rest.split_once(' ')?;
        let source = rest.strip_prefix("(proc-macro)").unwrap_or(rest);
        source.trim_start().strip_prefix('(')?.strip_suffix(')')
    }

    /// Whether it is a part of Bevy, or replaces a crate that Bevy uses.
    fn is_of_bevy(self) -> bool {
        self.source().is_some() || self.name() == "bevy" || self.name().starts_with("bevy_")
    }
}

impl fmt::Display for Crate<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "`{} {}`", self.name(), self.version())
    }
}

/// The crates of a program or library.
pub(super) struct Crates<'a> {
    tree: Tree<'a>,
    /// Bevy and every crate below it. A crate that is compiled for build scripts too can have two lists
    /// of features.
    shared: BTreeMap<Crate<'a>, BTreeSet<&'a str>>,
}

impl<'a> Crates<'a> {
    /// Reads the output of `cargo tree` with the arguments in [`TREE`]. `bevy` is the source of Bevy.
    pub(super) fn parse(text: &'a str, bevy: Option<&str>) -> anyhow::Result<Self> {
        let tree = tree(text)?;
        let mut waiting: Vec<&str> = tree
            .keys()
            .copied()
            .filter(|line| {
                let found = Crate::of_line(line);
                found.name() == "bevy" && found.source() == bevy
            })
            .collect();
        anyhow::ensure!(!waiting.is_empty(), "the list of crates has no Bevy");
        let mut lines: BTreeSet<&str> = waiting.iter().copied().collect();
        while let Some(line) = waiting.pop() {
            waiting.extend(tree[line].iter().copied().filter(|line| lines.insert(line)));
        }
        let mut shared: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
        for line in lines {
            let features = line.split_once('\t').map_or("", |(_, features)| features);
            let variants = shared.entry(Crate::of_line(line)).or_default();
            variants.insert(features);
        }
        Ok(Self { tree, shared })
    }

    /// Bevy itself.
    pub(super) fn bevy(&self) -> Option<Crate<'a>> {
        self.shared
            .keys()
            .copied()
            .find(|found| found.name() == "bevy")
    }

    /// The crates that Bevy does not take from crates.io.
    pub(super) fn other_sources(&self) -> impl Iterator<Item = (Crate<'a>, &'a str)> + '_ {
        self.shared
            .keys()
            .filter_map(|found| Some((*found, found.source()?)))
    }

    /// The features of a shared crate.
    pub(super) fn features(&self, of: Crate) -> BTreeSet<&'a str> {
        let variants = self.shared.iter().filter(|(found, _)| **found == of);
        variants
            .flat_map(|(_, variants)| variants.iter().flat_map(|features| features.split(',')))
            .filter(|feature| !feature.is_empty())
            .collect()
    }

    /// Lists what an extension with the crates `extension` has different from this editor.
    pub(super) fn differences(&self, extension: &Self) -> Differences<'a> {
        let mut differences = Differences::default();
        let of_bevy: BTreeSet<_> = self
            .shared
            .keys()
            .filter(|found| found.is_of_bevy())
            .collect();
        let names: BTreeSet<_> = of_bevy.iter().map(|found| found.name()).collect();
        let all: BTreeSet<_> = extension
            .tree
            .keys()
            .map(|line| Crate::of_line(line))
            .collect();
        let is_other = |found: &Crate| names.contains(found.name()) && !of_bevy.contains(found);
        differences.other_bevy = all.into_iter().filter(is_other).collect();

        for (found, variants) in &self.shared {
            let Some(others) = extension.shared.get(found) else {
                continue;
            };
            let (editor, extension) = (self.features(*found), extension.features(*found));
            let added = extension.difference(&editor);
            differences
                .added
                .extend(added.map(|feature| (*found, *feature)));
            let missing: Vec<_> = editor.difference(&extension).copied().collect();
            if !missing.is_empty() {
                differences.missing.push((*found, missing));
            } else if variants != others && editor == extension {
                differences.build_scripts.push(*found);
            }
        }
        let new = extension.shared.keys().copied();
        let new = new.filter(|found| !self.shared.contains_key(found));
        differences.versions = new.collect();
        differences
    }

    fn versions(&self, name: &str) -> Vec<&'a str> {
        let found = self.shared.keys().filter(|found| found.name() == name);
        found.map(|found| found.version()).collect()
    }
}

/// What an extension has different from the editor.
#[derive(Default, Debug, PartialEq)]
pub(super) struct Differences<'a> {
    /// Crates of Bevy from another source than the editor's.
    other_bevy: Vec<Crate<'a>>,
    /// Features that only the extension has.
    added: Vec<(Crate<'a>, &'a str)>,
    /// Features that only the editor has.
    pub(super) missing: Vec<(Crate<'a>, Vec<&'a str>)>,
    /// Crates with the same features in other places.
    build_scripts: Vec<Crate<'a>>,
    /// Crates in versions that the editor does not have.
    versions: Vec<Crate<'a>>,
}

impl Differences<'_> {
    pub(super) fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Describes each difference and what in the extension causes it.
    pub(super) fn describe(&self, editor: &Crates, causes: &Causes) -> Vec<String> {
        let needed = |found: &Crate| {
            let cause = causes.of_crate(*found, editor);
            cause.map_or_else(String::new, |cause| format!(", needed by {cause}"))
        };
        if !self.other_bevy.is_empty() {
            let other = self.other_bevy.iter().map(|found| {
                let source = found.source().unwrap_or("crates.io");
                format!(
                    "{found} from {source} is not the editor's Bevy{}",
                    needed(found)
                )
            });
            return other.collect();
        }
        let mut lines = BTreeSet::new();
        for (found, feature) in &self.added {
            lines.extend(causes.of_feature(*found, feature, editor));
        }
        if lines.is_empty() {
            lines.extend(self.added.iter().map(|(found, feature)| {
                format!("the editor's {found} lacks the feature `{feature}`")
            }));
        }
        for (found, features) in &self.missing {
            let features = features.join("`, `");
            lines.insert(format!("{found} lacks `{features}`, which the editor has"));
        }
        for found in &self.build_scripts {
            lines.insert(format!(
                "{found} has other features in build scripts and macros"
            ));
        }
        let (direct, others): (Vec<Crate>, Vec<Crate>) = self
            .versions
            .iter()
            .partition(|found| causes.of_crate(**found, editor).is_some());
        for versions in [direct, others] {
            if lines.is_empty() {
                lines.extend(versions.into_iter().map(|found| {
                    let (name, version, needed) = (found.name(), found.version(), needed(&found));
                    match editor.versions(name).join(" and ").as_str() {
                        "" => format!("the editor has no `{name}`{needed}"),
                        known => format!(
                            "the editor has `{name}` {known}, and the extension {version}{needed}"
                        ),
                    }
                }));
            }
        }
        lines.into_iter().collect()
    }
}

/// Which crate turns on which feature.
pub(super) struct Causes<'a> {
    /// The lines of the tree, each with the lines above it.
    above: Tree<'a>,
}

impl<'a> Causes<'a> {
    /// Reads the output of `cargo tree` with the arguments in [`TREE_WITH_FEATURES`].
    pub(super) fn parse(text: &'a str) -> anyhow::Result<Self> {
        let mut above = Tree::new();
        for (line, below) in tree(text)? {
            for other in below {
                above
                    .entry(name_of_line(other))
                    .or_default()
                    .insert(name_of_line(line));
            }
        }
        Ok(Self { above })
    }

    /// Finds the features of shared crates that lead to `feature` of `found`, and who turns them on.
    fn of_feature(&self, found: Crate, feature: &str, editor: &Crates) -> BTreeSet<String> {
        let is_known = |name: &str, feature: &str| {
            let mut crates = editor.shared.keys().filter(|found| found.name() == name);
            crates.any(|found| editor.features(*found).contains(feature))
        };
        let own = self.crates_of_bevy(editor);
        let is_inside = |name: &str| own.contains(name) || !editor.versions(name).is_empty();

        let start = format!("{} feature \"{feature}\"", found.name());
        let mut causes = BTreeSet::new();
        let mut seen = BTreeSet::from([start.as_str()]);
        let mut waiting = VecDeque::from([(start.as_str(), (found.name(), feature))]);
        while let Some((line, last)) = waiting.pop_front() {
            for other in self.above.get(line).into_iter().flatten() {
                let next = match feature_of_line(other) {
                    Some((name, feature)) if is_inside(name) => {
                        let is_new = !is_known(name, feature);
                        let is_shared = !editor.versions(name).is_empty();
                        is_new.then_some(if is_shared { (name, feature) } else { last })
                    }
                    None if editor.shared.contains_key(&Crate(other)) => None,
                    None if own.contains(Crate(other).name()) => Some(last),
                    _ => {
                        let (name, feature) = last;
                        let cause = cause(other);
                        causes.insert(format!(
                            "the editor's `{name}` lacks the feature `{feature}`, which {cause} turns on"
                        ));
                        None
                    }
                };
                if let Some(next) = next.filter(|_| seen.insert(other)) {
                    waiting.push_back((other, next));
                }
            }
        }
        causes
    }

    /// The names of the crates that are from the same folder or repository as the editor's Bevy.
    fn crates_of_bevy(&self, editor: &Crates) -> BTreeSet<&'a str> {
        let bevy = editor.bevy().and_then(Crate::source);
        let is_own = |found: &Crate| match (found.source(), bevy) {
            (Some(source), Some(bevy)) => source
                .strip_prefix(bevy)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with("/crates/")),
            _ => false,
        };
        let crates = self.above.keys().map(|line| Crate(line));
        crates.filter(is_own).map(Crate::name).collect()
    }

    /// Finds a crate that the editor does not have and that asks for `found`.
    fn of_crate(&self, found: Crate, editor: &Crates) -> Option<String> {
        let mut seen = BTreeSet::from([found.0]);
        let mut waiting = VecDeque::from([found.0]);
        while let Some(line) = waiting.pop_front() {
            for other in self.above.get(line).into_iter().flatten() {
                let name = other.split(' ').next().unwrap_or_default();
                if editor.versions(name).is_empty() {
                    return Some(cause(other));
                }
                if name == found.name() && seen.insert(other) {
                    waiting.push_back(other);
                }
            }
        }
        None
    }
}

fn name_of_line(line: &str) -> &str {
    let line = Crate::of_line(line).0;
    line.strip_suffix(" (command-line)").unwrap_or(line)
}

/// Reads `name feature "feature"`.
fn feature_of_line(line: &str) -> Option<(&str, &str)> {
    let (name, feature) = line.split_once(" feature \"")?;
    Some((name, feature.strip_suffix('"')?))
}

fn cause(line: &str) -> String {
    match feature_of_line(line) {
        Some((name, feature)) => format!("the feature `{feature}` of `{name}`"),
        None => Crate(line).to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EDITOR: &str = "0editor v0.0.0 (/bevy/editor)\t
1bevy v0.20.0 (/bevy)\tpng
2bevy_math v0.20.0 (/bevy/crates/bevy_math)\t
3glam v0.34.2\tstd
2syn v2.0.0\tfull
1toml v1.0.0\t
2serde v1.0.0\tstd
";

    fn crates(text: &str) -> Crates<'_> {
        Crates::parse(text, Some("/bevy")).unwrap()
    }

    fn described(tree: &str, features: &str) -> Vec<String> {
        let editor = crates(EDITOR);
        let differences = editor.differences(&crates(tree));
        assert!(!differences.is_empty());
        differences.describe(&editor, &Causes::parse(features).unwrap())
    }

    #[test]
    fn reads_the_parts_of_a_crate() {
        let found = Crate("bevy_derive v0.20.0-dev (proc-macro) (/a folder/bevy_derive)");
        assert_eq!(found.name(), "bevy_derive");
        assert_eq!(found.version(), "0.20.0-dev");
        assert_eq!(found.source(), Some("/a folder/bevy_derive"));
        assert_eq!(Crate("syn v2.0.0").source(), None);
        assert_eq!(Crate("serde_derive v1.0.0 (proc-macro)").source(), None);
    }

    #[test]
    fn only_bevy_and_the_crates_below_it_are_shared() {
        let editor = crates(EDITOR);
        let names: Vec<_> = editor.shared.keys().map(|found| found.name()).collect();
        assert_eq!(names, ["bevy", "bevy_math", "glam", "syn"]);
        let other = EDITOR
            .replace("0editor v0.0.0 (/bevy/editor)", "0other v1.0.0 (/other)")
            .replace("serde v1.0.0\tstd", "serde v1.0.1\tstd,derive");
        assert!(editor.differences(&crates(&other)).is_empty());
    }

    #[test]
    fn a_crate_that_was_listed_before_keeps_what_is_below_it() {
        let text = "0editor v0.0.0 (/bevy/editor)\t
1bevy_math v0.20.0 (/bevy/crates/bevy_math)\t
2glam v0.34.2\tstd
1bevy v0.20.0 (/bevy)\tpng
2bevy_math v0.20.0 (/bevy/crates/bevy_math)\t (*)
2syn v2.0.0\tfull
";
        assert!(crates(EDITOR).differences(&crates(text)).is_empty());
    }

    #[test]
    fn names_the_dependency_that_turns_on_a_feature() {
        let tree = EDITOR.replace("\tstd\n2syn", "\tserde,std\n2syn");
        let features = "0clash v0.1.0 (/clash)\t
1physics feature \"serialize\"
2physics v0.8.0\t
3glam feature \"serde\"
4glam v0.34.2\tserde,std
1bevy v0.20.0 (/bevy)\tpng
2bevy_math v0.20.0 (/bevy/crates/bevy_math)\t
3glam feature \"std\"
";
        assert_eq!(
            described(&tree, features),
            ["the editor's `glam` lacks the feature `serde`, which `physics 0.8.0` turns on"]
        );
    }

    #[test]
    fn names_the_first_feature_of_a_chain_through_shared_crates() {
        let tree = EDITOR
            .replace("\tpng", "\tpng,serialize")
            .replace("bevy_math)\t", "bevy_math)\tserialize")
            .replace("\tstd\n2syn", "\tserde,std\n2syn");
        let features = "0clash v0.1.0 (/clash)\t
1physics feature \"serialize\"
2bevy feature \"serialize\"
3bevy v0.20.0 (/bevy)\tpng,serialize
4bevy_math v0.20.0 (/bevy/crates/bevy_math)\tserialize
3bevy_math feature \"serialize\"
4glam feature \"serde\"
";
        assert_eq!(
            described(&tree, features),
            ["the editor's `bevy` lacks the feature `serialize`, which the feature `serialize` of `physics` turns on"]
        );
    }

    #[test]
    fn names_the_dependency_that_needs_another_version() {
        let tree = EDITOR.replace("glam v0.34.2", "glam v0.34.5");
        let features = "0clash v0.1.0 (/clash)\t
1physics v0.8.0\t
2glam v0.34.5\tstd
1bevy v0.20.0 (/bevy)\tpng
2bevy_math v0.20.0 (/bevy/crates/bevy_math)\t
3glam v0.34.5\tstd
";
        assert_eq!(
            described(&tree, features),
            ["the editor has `glam` 0.34.2, and the extension 0.34.5, needed by `physics 0.8.0`"]
        );
    }

    #[test]
    fn leaves_out_versions_that_follow_from_another() {
        let tree = EDITOR
            .replace("glam v0.34.2", "glam v0.34.5")
            .replace("syn v2.0.0", "syn v2.0.1");
        let features = "0clash v0.1.0 (/clash)\t
1glam v0.34.5\tstd
1bevy v0.20.0 (/bevy)\tpng
2syn v2.0.1\tfull
";
        assert_eq!(
            described(&tree, features),
            ["the editor has `glam` 0.34.2, and the extension 0.34.5, needed by `clash 0.1.0`"]
        );
        let other = EDITOR.replace("syn v2.0.0", "syn v2.0.1");
        assert_eq!(
            described(&other, features),
            ["the editor has `syn` 2.0.0, and the extension 2.0.1"]
        );
    }

    #[test]
    fn names_the_feature_that_adds_a_crate_of_bevy() {
        let tree = EDITOR
            .replace("\tpng", "\tpng,solari")
            .replace("bevy_math)\t", "bevy_math)\trays");
        let features = "0clash v0.1.0 (/clash)\t
1bevy feature \"solari\"
2bevy v0.20.0 (/bevy)\tpng,solari
2bevy_solari feature \"default\"
3bevy_solari v0.20.0 (/bevy/crates/bevy_solari)\t
4bevy_math feature \"rays\"
";
        assert_eq!(
            described(&tree, features),
            ["the editor's `bevy` lacks the feature `solari`, which `clash 0.1.0` turns on"]
        );
    }

    #[test]
    fn names_a_dependency_with_another_bevy() {
        let other = "1physics v0.8.0\t\n2bevy_math v0.19.0\t\n";
        let tree = format!("{EDITOR}{other}");
        let features = format!("0clash v0.1.0 (/clash)\t\n{other}");
        assert_eq!(
            described(&tree, &features),
            ["`bevy_math 0.19.0` from crates.io is not the editor's Bevy, needed by `physics 0.8.0`"]
        );
    }

    #[test]
    fn lists_features_that_only_the_editor_has() {
        let tree = EDITOR.replace("\tfull", "\t");
        let editor = crates(EDITOR);
        let extension = crates(&tree);
        let differences = editor.differences(&extension);
        assert_eq!(differences.missing, [(Crate("syn v2.0.0"), vec!["full"])]);
    }

    #[test]
    fn notices_features_that_only_build_scripts_have() {
        let two = |build_scripts: &str| {
            EDITOR.replace(
                "2syn",
                &format!("2serde v1.0.0\tstd\n2serde v1.0.0\t{build_scripts}\n2syn"),
            )
        };
        let (editor, other) = (two("alloc,std"), two("alloc"));
        let differences = crates(&editor).differences(&crates(&other));
        assert_eq!(differences.build_scripts, [Crate("serde v1.0.0")]);
        let lines =
            differences.describe(&crates(&editor), &Causes::parse("0clash v0.1.0\t").unwrap());
        assert_eq!(
            lines,
            ["`serde 1.0.0` has other features in build scripts and macros"]
        );
        assert!(crates(&editor).differences(&crates(&editor)).is_empty());
    }

    #[test]
    fn other_text_is_an_error() {
        for text in ["", "bevy v0.20.0", "0other v1.0.0\t"] {
            assert!(Crates::parse(text, None).is_err());
        }
    }
}
