use alloc::{format, string::String, sync::Arc};
use core::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    process,
};

use bevy_app::AppExit;
use bevy_asset::uuid::Uuid;
use bevy_ecs::{prelude::*, reflect::ReflectResource};
use bevy_log::{error, info};
use bevy_reflect::{prelude::ReflectDefault, Reflect};
use bevy_remote::http::{HeaderValue, HostPort, Parts, StatusCode};
#[cfg(feature = "bevy_settings")]
use bevy_settings::{ReflectSettingsGroup, SettingsGroup};
use serde::{Deserialize, Serialize};

/// Whether scripts on this machine can use the editor. It is saved between runs with the
/// `bevy_settings` feature and `SettingsPlugin`.
///
/// Turning it off refuses all requests at once. Turning it on while the editor runs has an effect only
/// if it was on at the start.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
#[reflect(Resource, Default, Clone, Debug, PartialEq)]
#[cfg_attr(feature = "bevy_settings", derive(SettingsGroup))]
#[cfg_attr(feature = "bevy_settings", reflect(SettingsGroup))]
#[cfg_attr(
    feature = "bevy_settings",
    settings_group(group = "remote", file = "editor")
)]
pub struct EditorRemoteSettings {
    /// Whether requests are answered.
    pub enabled: bool,
}

impl Default for EditorRemoteSettings {
    fn default() -> Self {
        Self { enabled: true }
    }
}

/// What a script needs to reach the editor, as JSON in the
/// [`address_file`](super::EditorRemotePlugin::address_file).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct EditorRemoteAddress {
    /// Where requests are sent to.
    pub url: String,
    /// The token for the header `Authorization: Bearer <token>`.
    pub token: String,
    /// The process id of the editor. The file is left behind if that was killed.
    pub process: u32,
}

/// Reads the address of a running editor.
pub fn read_address(file: &Path) -> io::Result<EditorRemoteAddress> {
    Ok(serde_json::from_slice(&fs::read(file)?)?)
}

/// Decides which requests are answered, and keeps the file with the address.
#[derive(Resource)]
pub(super) struct Guard {
    file: PathBuf,
    token: String,
    port: Arc<AtomicU16>,
    is_open: Arc<AtomicBool>,
    is_written: bool,
}

impl Guard {
    pub(super) fn new(file: PathBuf) -> Self {
        Self {
            file,
            token: format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple()),
            port: Arc::default(),
            is_open: Arc::default(),
            is_written: false,
        }
    }

    pub(super) fn check(
        &self,
    ) -> impl Fn(&Parts) -> Result<(), StatusCode> + Send + Sync + 'static {
        let token = format!("Bearer {}", self.token);
        let (port, is_open) = (Arc::clone(&self.port), Arc::clone(&self.is_open));
        move |request| {
            if !is_open.load(Ordering::Acquire) {
                return Err(StatusCode::SERVICE_UNAVAILABLE);
            }
            let text = |name: &str| request.headers.get(name).map(HeaderValue::as_bytes);
            let port = port.load(Ordering::Acquire);
            let mut hosts = request.headers.get_all("host").iter();
            let host = hosts.next().filter(|_| hosts.next().is_none());
            let is_local = ["127.0.0.1", "localhost", "[::1]"]
                .iter()
                .any(|name| host.is_some_and(|host| *host == format!("{name}:{port}")));
            if !is_local || request.headers.contains_key("origin") {
                return Err(StatusCode::FORBIDDEN);
            }
            match text("authorization") {
                Some(given) if is_same(given, token.as_bytes()) => Ok(()),
                _ => Err(StatusCode::UNAUTHORIZED),
            }
        }
    }

    fn address(&self) -> EditorRemoteAddress {
        let port = self.port.load(Ordering::Relaxed);
        EditorRemoteAddress {
            url: format!("http://127.0.0.1:{port}"),
            token: self.token.clone(),
            process: process::id(),
        }
    }

    fn open(&mut self) {
        match write_private(&self.file, &self.address()) {
            Ok(()) => {
                self.is_written = true;
                self.is_open.store(true, Ordering::Release);
                info!("scripts find the editor through {}", self.file.display());
            }
            Err(error) => error!(
                "scripts cannot use the editor, because {} cannot be written: {error}",
                self.file.display()
            ),
        }
    }

    fn close(&mut self) {
        self.is_open.store(false, Ordering::Release);
        if self.is_written {
            self.is_written = false;
            let known = read_address(&self.file);
            if known.is_ok_and(|known| known.token == self.token) {
                let _ = fs::remove_file(&self.file);
            }
        }
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        self.close();
    }
}

/// Compares in a time that does not depend on where the texts differ.
fn is_same(given: &[u8], expected: &[u8]) -> bool {
    given.len() == expected.len()
        && given
            .iter()
            .zip(expected)
            .fold(0, |differences, (given, expected)| {
                differences | (given ^ expected)
            })
            == 0
}

/// Writes a new file that only the user can read, and moves it to `file`.
fn write_private(file: &Path, address: &EditorRemoteAddress) -> io::Result<()> {
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    let new = file.with_extension(format!("{}.new", process::id()));
    let _ = fs::remove_file(&new);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let write = |mut new: File| {
        let text = serde_json::to_string_pretty(address)?;
        new.write_all(text.as_bytes())
    };
    let written = options
        .open(&new)
        .and_then(write)
        .and_then(|()| fs::rename(&new, file));
    if written.is_err() {
        let _ = fs::remove_file(&new);
    }
    written
}

pub(super) fn write_address(port: Res<HostPort>, mut guard: ResMut<Guard>) {
    if port.0 != 0 {
        guard.port.store(port.0, Ordering::Release);
        guard.open();
    }
}

pub(super) fn follow_settings(settings: Res<EditorRemoteSettings>, mut guard: ResMut<Guard>) {
    if settings.is_changed()
        && settings.enabled != guard.is_written
        && guard.port.load(Ordering::Relaxed) != 0
    {
        match settings.enabled {
            true => guard.open(),
            false => guard.close(),
        }
    }
}

pub(super) fn remove_address_on_exit(mut exits: MessageReader<AppExit>, mut guard: ResMut<Guard>) {
    if exits.read().next().is_some() {
        guard.close();
    }
}
