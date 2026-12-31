//! Lets the program that starts an app reach it over the Bevy Remote Protocol.

#![cfg(not(target_family = "wasm"))]

use alloc::sync::Arc;
use core::{net::SocketAddr, time::Duration};
use std::{env, fs, io, path::PathBuf};

use bevy_app::{App, Plugin, Startup};
use bevy_ecs::{resource::Resource, system::Res};
use bevy_log::error;
use bevy_window::EventLoopWaker;

use crate::{
    http::{serve, Headers, Mailbox, Parts, RequestRules, StatusCode, DEFAULT_ADDR},
    time_methods::add_missing_time_methods,
    BrpSender, RemoteMethods, RemotePlugin,
};

/// The environment variable that names the file [`LaunchRemotePlugin`] writes its address to, such as
/// `127.0.0.1:40123`.
pub const LAUNCH_REMOTE_VAR: &str = "BEVY_LAUNCH_REMOTE";

/// The environment variable with the token that [`LaunchRemotePlugin`] asks for.
pub const LAUNCH_REMOTE_TOKEN_VAR: &str = "BEVY_LAUNCH_REMOTE_TOKEN";

const MAX_REQUEST_SIZE: usize = 4 * 1024 * 1024;
const MAX_CONNECTIONS: usize = 16;
const HEADER_TIME: Duration = Duration::from_secs(1);

/// Answers the program that started the app over the Bevy Remote Protocol. Without
/// [`LAUNCH_REMOTE_VAR`] and [`LAUNCH_REMOTE_TOKEN_VAR`] the plugin does nothing.
///
/// The server listens on a free port of 127.0.0.1 and writes its address to the file in
/// [`LAUNCH_REMOTE_VAR`]. A request needs the header `Authorization: Bearer <token>`. The folder of the
/// file should be private to the user, as whoever can write there can send the token somewhere else.
///
/// It offers the methods of the app's own [`RemotePlugin`], if there is one, and the
/// [`time.*`](crate::time_methods) methods. It works beside a
/// [`RemoteHttpPlugin`](crate::http::RemoteHttpPlugin) of the app.
///
/// `DefaultPlugins` and `MinimalPlugins` contain this plugin with the `launch_remote` feature of `bevy`.
#[derive(Default)]
pub struct LaunchRemotePlugin;

#[derive(Resource, Clone)]
struct LaunchRemote {
    address_file: PathBuf,
    token: String,
}

impl Plugin for LaunchRemotePlugin {
    fn build(&self, app: &mut App) {
        let variable = |name| env::var_os(name).filter(|value| !value.is_empty());
        let Some(address_file) = variable(LAUNCH_REMOTE_VAR) else {
            return;
        };
        match variable(LAUNCH_REMOTE_TOKEN_VAR).and_then(|token| token.into_string().ok()) {
            Some(token) => {
                app.insert_resource(LaunchRemote {
                    address_file: address_file.into(),
                    token,
                });
            }
            None => error!("{LAUNCH_REMOTE_VAR} is not used without {LAUNCH_REMOTE_TOKEN_VAR}"),
        }
    }

    fn finish(&self, app: &mut App) {
        if !app.world().contains_resource::<LaunchRemote>() {
            return;
        }
        if !app.is_plugin_added::<RemotePlugin>() {
            RemotePlugin::empty().build(app);
        }
        add_missing_time_methods(app.world_mut());
        app.add_systems(Startup, start_server);
    }
}

fn start_server(
    launch: Res<LaunchRemote>,
    sender: Res<BrpSender>,
    waker: Option<Res<EventLoopWaker>>,
    methods: Res<RemoteMethods>,
) {
    let token = format!("Bearer {}", launch.token);
    let check = move |request: &Parts| match request.headers.get("authorization") {
        Some(given) if given.as_bytes() == token.as_bytes() => Ok(()),
        _ => Err(StatusCode::UNAUTHORIZED),
    };
    let rules = RequestRules {
        check: Some(Arc::new(check)),
        max_size: Some(MAX_REQUEST_SIZE),
        max_connections: Some(MAX_CONNECTIONS),
        header_time: Some(HEADER_TIME),
    };
    let started = serve(
        (DEFAULT_ADDR, 0),
        Mailbox::new(&sender, waker.as_deref()),
        &methods,
        &Headers::new(),
        &rules,
    )
    .and_then(|port| write_address(&launch, SocketAddr::new(DEFAULT_ADDR, port)));
    if let Err(error) = started {
        error!("The program that started the app cannot reach it: {error}");
    }
}

/// Writes the whole file at once, so that no reader finds a part of the address.
fn write_address(launch: &LaunchRemote, address: SocketAddr) -> io::Result<()> {
    let mut new = launch.address_file.clone().into_os_string();
    new.push(".new");
    fs::write(&new, address.to_string())?;
    fs::rename(&new, &launch.address_file)
}

#[cfg(all(test, feature = "client"))]
mod tests {
    use super::*;
    use crate::{
        client::{BrpClient, BrpClientError},
        http::RemoteHttpPlugin,
        time_methods::{BrpTimeResponse, BRP_TIME_PAUSE, BRP_TIME_STATUS},
    };
    use bevy_app::TaskPoolPlugin;
    use bevy_tasks::{block_on, poll_once};
    use bevy_time::{Time, TimePlugin, Virtual};
    use serde_json::Value;
    use std::{io::Read, net::TcpStream, process, thread, time::Instant};

    struct Launched {
        app: App,
        file: PathBuf,
        address: SocketAddr,
    }

    impl Launched {
        fn new(name: &str, setup: impl FnOnce(&mut App)) -> Self {
            let file = env::temp_dir().join(format!("bevy_remote_{}_{name}", process::id()));
            let mut app = App::new();
            app.add_plugins((TaskPoolPlugin::default(), LaunchRemotePlugin, TimePlugin))
                .insert_resource(LaunchRemote {
                    address_file: file.clone(),
                    token: "secret".into(),
                });
            setup(&mut app);
            app.finish();
            app.cleanup();
            app.update();
            let address = fs::read_to_string(&file).unwrap().parse().unwrap();
            Self { app, file, address }
        }

        fn client(&self) -> BrpClient {
            BrpClient::localhost(self.address.port()).with_token("secret")
        }

        fn call(&mut self, client: &BrpClient, method: &str) -> Result<Value, BrpClientError> {
            let mut answer = client.spawn_call(method, None);
            loop {
                if let Some(answer) = block_on(poll_once(&mut answer)) {
                    return answer;
                }
                self.app.update();
                thread::sleep(Duration::from_millis(1));
            }
        }
    }

    impl Drop for Launched {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.file);
        }
    }

    #[test]
    fn an_app_without_a_remote_plugin_can_be_paused_by_who_started_it() {
        let mut launched = Launched::new("alone", |_| {});
        assert!(launched.address.ip().is_loopback());
        let client = launched.client();
        let answer = launched.call(&client, BRP_TIME_PAUSE).unwrap();
        assert!(
            serde_json::from_value::<BrpTimeResponse>(answer)
                .unwrap()
                .paused
        );
        let time = launched.app.world().resource::<Time<Virtual>>();
        assert!(time.is_paused());
        assert!(launched.call(&client, "world.query").is_err());
    }

    #[test]
    fn files_beside_the_address_are_kept() {
        let kept = env::temp_dir().join(format!("bevy_remote_{}_named.new", process::id()));
        fs::write(&kept, "kept").unwrap();
        let launched = Launched::new("named.address", |_| {});
        assert!(launched.file.exists());
        assert_eq!(fs::read_to_string(&kept).unwrap(), "kept");
        fs::remove_file(&kept).unwrap();
    }

    #[test]
    fn a_request_without_the_token_is_refused() {
        let mut launched = Launched::new("token", |_| {});
        let port = launched.address.port();
        for client in [
            BrpClient::localhost(port),
            BrpClient::localhost(port).with_token("guess"),
        ] {
            let answer = launched.call(&client, BRP_TIME_PAUSE);
            assert!(matches!(answer, Err(BrpClientError::InvalidResponse(_))));
        }
        let time = launched.app.world().resource::<Time<Virtual>>();
        assert!(!time.is_paused());
    }

    #[test]
    fn a_request_wakes_an_app_that_waits_for_events() {
        use core::sync::atomic::{AtomicUsize, Ordering};

        let wakes = Arc::new(AtomicUsize::new(0));
        let mut launched = Launched::new("wake", |app| {
            let wakes = wakes.clone();
            app.insert_resource(EventLoopWaker::new(move || {
                wakes.fetch_add(1, Ordering::Relaxed);
            }));
        });
        let mut answer = launched.client().spawn_call(BRP_TIME_PAUSE, None);
        let started = Instant::now();
        while wakes.load(Ordering::Relaxed) == 0 {
            assert!(started.elapsed() < Duration::from_secs(10));
            thread::sleep(Duration::from_millis(1));
        }
        launched.app.update();
        let answer = loop {
            if let Some(answer) = block_on(poll_once(&mut answer)) {
                break answer;
            }
            assert!(started.elapsed() < Duration::from_secs(10));
            thread::sleep(Duration::from_millis(1));
        };
        assert!(answer.is_ok());
        assert_eq!(wakes.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn connections_that_send_nothing_are_closed_soon() {
        let mut launched = Launched::new("idle", |_| {});
        let started = Instant::now();
        let idle = (0..MAX_CONNECTIONS)
            .map(|_| TcpStream::connect(launched.address).unwrap())
            .collect::<Vec<_>>();
        for mut connection in idle {
            let limit = Some(Duration::from_secs(10));
            connection.set_read_timeout(limit).unwrap();
            let mut answer = Vec::new();
            connection.read_to_end(&mut answer).unwrap();
        }
        assert!(started.elapsed() < Duration::from_secs(10));
        let client = launched.client();
        assert!(launched.call(&client, BRP_TIME_STATUS).is_ok());
    }

    #[test]
    fn it_works_beside_the_server_of_the_app() {
        let mut launched = Launched::new("beside", |app| {
            app.add_plugins((
                RemotePlugin::empty(),
                RemoteHttpPlugin::default().with_port(0),
            ));
        });
        let own = launched.app.world().resource::<crate::http::HostPort>().0;
        assert_ne!(own, launched.address.port());
        for client in [launched.client(), BrpClient::localhost(own)] {
            assert!(launched.call(&client, BRP_TIME_STATUS).is_ok());
        }
    }

    #[test]
    fn nothing_listens_unless_the_app_was_started_for_it() {
        let mut app = App::new();
        app.add_plugins((TaskPoolPlugin::default(), LaunchRemotePlugin, TimePlugin));
        app.finish();
        app.cleanup();
        app.update();
        assert!(!app.world().contains_resource::<RemoteMethods>());
    }
}
