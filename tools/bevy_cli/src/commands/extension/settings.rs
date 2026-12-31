//! Works out the settings that the editor was built with, for a build that ends up with the same names.
//!
//! Cargo puts the settings of the profile into the names in a library, and it takes them from more places
//! than the manifest. A setting without a value there is not the same as one with its default, and
//! nothing on the command line takes a value away again.

use alloc::collections::BTreeSet;
use core::iter;
use std::{
    env, fs,
    path::{Path, PathBuf},
};

use anyhow::Context;
use toml::{Table, Value};

use super::editor::Editor;

/// The settings that a profile can have in environment variables.
const KEYS: [&str; 12] = [
    "codegen-units",
    "debug",
    "debug-assertions",
    "incremental",
    "inherits",
    "lto",
    "opt-level",
    "overflow-checks",
    "panic",
    "rpath",
    "split-debuginfo",
    "strip",
];
const BUILD_OVERRIDE: &str = "build-override";

/// A configuration file of Cargo.
pub(super) type Configuration = (PathBuf, Table);

impl Editor {
    /// The profile of the editor and the ones it inherits from, starting with its own.
    fn profiles(&self) -> anyhow::Result<Vec<(String, Table)>> {
        let mut tables = Table::new();
        for text in iter::once(&self.manifest).chain(&self.configuration) {
            let file: Table = text
                .parse()
                .context("cannot read the profiles of the editor")?;
            if let Some(Value::Table(found)) = file.get("profile") {
                merge(&mut tables, found);
            }
        }
        let mut profiles: Vec<(String, Table)> = Vec::new();
        let mut next = Some(self.profile.clone());
        while let Some(name) = next.filter(|name| profiles.iter().all(|(other, _)| other != name)) {
            let mut table = match tables.remove(&name) {
                Some(Value::Table(table)) => table,
                _ => Table::new(),
            };
            merge(&mut table, &self.variables(&name));
            let parent = table.get("inherits").and_then(Value::as_str);
            let parent = parent.or(match &*name {
                "test" => Some("dev"),
                "bench" => Some("release"),
                _ => None,
            });
            next = parent.map(str::to_owned);
            profiles.push((name, table));
        }
        Ok(profiles)
    }

    /// The settings of a profile in environment variables.
    fn variables(&self, profile: &str) -> Table {
        let read = |prefix: &str| {
            let found = KEYS.iter().filter_map(|key| {
                let name = format!("{prefix}_{}", variable(key));
                Some(((*key).to_owned(), literal(self.environment.get(&name)?)))
            });
            found.collect::<Table>()
        };
        let prefix = format!("CARGO_PROFILE_{}", variable(profile));
        let mut settings = read(&prefix);
        let build_override = read(&format!("{prefix}_{}", variable(BUILD_OVERRIDE)));
        if !build_override.is_empty() {
            settings.insert(BUILD_OVERRIDE.to_owned(), build_override.into());
        }
        settings
    }

    /// The settings for the build of an extension, as a configuration file. The ones with a default have
    /// a value, so that they replace what other configuration files say.
    pub(super) fn settings(&self) -> anyhow::Result<Table> {
        let profiles = self.profiles()?;
        let is_dev = profiles.last().is_some_and(|(name, _)| name == "dev");
        let mut settings = Table::from_iter([
            ("opt-level".to_owned(), if is_dev { 0 } else { 3 }.into()),
            ("debug".to_owned(), is_dev.into()),
            ("debug-assertions".to_owned(), is_dev.into()),
            ("overflow-checks".to_owned(), is_dev.into()),
            ("lto".to_owned(), false.into()),
            ("panic".to_owned(), "unwind".into()),
            ("incremental".to_owned(), is_dev.into()),
            ("rpath".to_owned(), false.into()),
        ]);
        for (_, table) in profiles.iter().rev() {
            merge(&mut settings, table);
        }

        let mut incremental = settings["incremental"].clone();
        for text in &self.configuration {
            let file: Table = text.parse().context("cannot read the settings")?;
            let build = file.get("build").and_then(|build| build.get("incremental"));
            incremental = build.cloned().unwrap_or(incremental);
        }
        let profile = Table::from_iter([(self.profile.clone(), settings.into())]);
        let build = Table::from_iter([("incremental".to_owned(), incremental)]);
        Ok(Table::from_iter([
            ("profile".to_owned(), profile.into()),
            ("build".to_owned(), build.into()),
        ]))
    }

    /// Checks that no configuration file has a setting that the editor was built without.
    pub(super) fn check_configurations(&self, files: &[Configuration]) -> anyhow::Result<()> {
        let settings = self.settings()?;
        let own = &settings["profile"][&self.profile];
        let known = own.as_table().map(paths).unwrap_or_default();
        let mut found = Vec::new();
        for (file, table) in files {
            let mut add = |setting: String| {
                found.push(format!("{} sets `{setting}`", file.display()));
            };
            for (name, _) in self.profiles()? {
                let profile = table.get("profile").and_then(|table| table.get(&name));
                let paths = profile.and_then(Value::as_table).map(paths);
                for path in paths.unwrap_or_default().difference(&known) {
                    add(format!("profile.{name}.{}", path.join(".")));
                }
            }
            let target = table.get("build").and_then(|build| build.get("target"));
            if self.platform.is_empty() && target.is_some() {
                add("build.target".to_owned());
            }
        }
        anyhow::ensure!(
            found.is_empty(),
            "the editor was built without these settings, and Cargo has no way to leave them out:\n  {}\n\
            Remove them while you pack. A profile can be in the Cargo.toml of the extension instead, which \
            packing does not read",
            found.join("\n  ")
        );
        Ok(())
    }
}

/// Reads the configuration files that Cargo uses in `folder`.
pub(super) fn configurations(folder: &Path) -> anyhow::Result<Vec<Configuration>> {
    let home = env::var_os("CARGO_HOME").map(PathBuf::from);
    let home = home.or_else(|| Some(env::home_dir()?.join(".cargo")));
    let folders = folder.ancestors().map(|folder| folder.join(".cargo"));
    let folders: BTreeSet<_> = folders.chain(home).collect();
    let files = folders
        .iter()
        .flat_map(|folder| ["config", "config.toml"].map(|name| folder.join(name)));
    files
        .filter_map(|file| Some((fs::read_to_string(&file).ok()?, file)))
        .map(|(text, file)| {
            let table = text.parse::<Table>();
            let table = table.with_context(|| format!("cannot read {}", file.display()))?;
            Ok((file, table))
        })
        .collect()
}

/// The names of all settings in `table`, with those of the tables around them.
fn paths(table: &Table) -> BTreeSet<Vec<String>> {
    let mut found = BTreeSet::new();
    for (name, value) in table {
        match value {
            Value::Table(table) => found.extend(paths(table).into_iter().map(|mut path| {
                path.insert(0, name.clone());
                path
            })),
            _ => _ = found.insert(vec![name.clone()]),
        }
    }
    found
}

/// The form that a name has in environment variables.
fn variable(name: &str) -> String {
    name.to_uppercase().replace('-', "_")
}

/// Puts the values of `new` over those in `table`.
fn merge(table: &mut Table, new: &Table) {
    for (name, value) in new {
        match (table.get_mut(name), value) {
            (Some(Value::Table(table)), Value::Table(new)) => merge(table, new),
            _ => _ = table.insert(name.clone(), value.clone()),
        }
    }
}

/// The TOML of a value that Cargo gives as text.
fn literal(value: &str) -> Value {
    let number = value.parse::<i64>().map(Value::from);
    let flag = value.parse::<bool>().map(Value::from);
    number.or(flag).unwrap_or_else(|_| value.into())
}

#[cfg(test)]
mod tests {
    use super::{super::editor::tests::editor, *};

    fn toml(text: &str) -> Table {
        text.parse().unwrap()
    }

    #[test]
    fn collects_the_settings_of_the_profile() {
        let expected = "[profile.release]
            opt-level = 3
            debug = 'line-tables-only'
            debug-assertions = false
            overflow-checks = false
            panic = 'unwind'
            incremental = false
            rpath = false
            lto = 'off'
            strip = true
            codegen-units = 8
            package.'*'.opt-level = 1
            build-override.opt-level = 2
            [build]
            incremental = true";
        assert_eq!(editor("").settings().unwrap(), toml(expected));
    }

    #[test]
    fn a_profile_has_the_settings_of_the_ones_it_inherits_from() {
        let mut editor = editor("");
        editor.profile = "small".to_owned();
        editor.configuration.clear();
        editor.manifest = "[profile.small]\ninherits = 'middle'\nopt-level = 's'\n\
            [profile.middle]\ninherits = 'dev'\nopt-level = 1\nstrip = true\n[profile.dev]\ndebug = 1"
            .to_owned();
        editor.environment = [("CARGO_PROFILE_MIDDLE_LTO", "thin")]
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .into();
        let expected = "[profile.small]
            inherits = 'middle'
            opt-level = 's'
            debug = 1
            debug-assertions = true
            overflow-checks = true
            panic = 'unwind'
            incremental = true
            rpath = false
            lto = 'thin'
            strip = true
            [build]
            incremental = true";
        assert_eq!(editor.settings().unwrap(), toml(expected));
        editor.manifest = "[profile.small]\ninherits = 'small'".to_owned();
        assert!(editor.settings().is_ok());
    }

    fn refused(editor: &Editor, configuration: &str) -> Option<String> {
        let file = ("/hello/.cargo/config.toml".into(), toml(configuration));
        let error = editor.check_configurations(&[file]).err()?;
        Some(error.to_string())
    }

    #[test]
    fn names_settings_that_the_editor_is_built_without() {
        let editor = editor("");
        for (setting, value) in [
            ("profile.release.split-debuginfo", "'off'"),
            ("profile.release.package.glam.opt-level", "3"),
            ("profile.release.build-override.codegen-units", "1"),
            ("build.target", "'wasm32-unknown-unknown'"),
        ] {
            let error = refused(&editor, &format!("{setting} = {value}")).unwrap();
            let expected = format!("/hello/.cargo/config.toml sets `{setting}`\n");
            assert!(error.contains(&expected), "{error}");
        }
    }

    #[test]
    fn settings_that_are_replaced_do_not_matter() {
        let mut editor = editor("");
        for configuration in [
            "profile.release.codegen-units = 1",
            "profile.release.overflow-checks = true",
            "profile.release.lto = true",
            "profile.release.build-override.opt-level = 0",
            "profile.dev.split-debuginfo = 'off'",
            "build.jobs = 2",
        ] {
            assert_eq!(refused(&editor, configuration), None);
        }
        editor.platform = "x86_64-unknown-linux-gnu".to_owned();
        assert_eq!(refused(&editor, "build.target = 'other'"), None);
    }
}
