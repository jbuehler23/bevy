//! The connection to the running game, which pauses its time and runs it frame by frame.

use alloc::collections::VecDeque;

use bevy::{
    asset::uuid::Uuid,
    operations::{
        operation::{AvailabilitySystem, ReasonSystem},
        prelude::*,
    },
    prelude::*,
    tasks::{block_on, poll_once, Task},
};
use bevy_remote::{
    client::{BrpClient, BrpClientError},
    launch::{LAUNCH_REMOTE_TOKEN_VAR, LAUNCH_REMOTE_VAR},
    time_methods::{
        BrpTimeResponse, BRP_TIME_PAUSE, BRP_TIME_RESUME, BRP_TIME_STATUS, BRP_TIME_STEP,
    },
};
use serde_json::Value;
use std::{
    fs, io,
    net::SocketAddr,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

use super::{Play, PlayState};

/// The time between two questions for the state of the game.
const STATUS_INTERVAL: Duration = Duration::from_millis(200);
/// How long an answer can take.
const ANSWER_LIMIT: Duration = Duration::from_secs(5);
/// How long a game can take to start before it counts as one that cannot be reached.
const START_LIMIT: Duration = Duration::from_secs(15);

const NOT_RUNNING: &str = "No game is running";
const NO_FEATURE: &str = "The game needs a Bevy version with the feature launch_remote";
const NO_PLUGIN: &str =
    "The game does not answer. It needs the LaunchRemotePlugin of Bevy, which DefaultPlugins contain";
const NO_ANSWER: &str = "The game does not answer";

/// The connection to one running game.
pub struct GameLink {
    address_file: PathBuf,
    token: String,
    started: Instant,
    client: Option<BrpClient>,
    port: u16,
    requests: VecDeque<&'static str>,
    call: Option<Call>,
    next_status: Instant,
    /// What the game last said about its time, if it answers.
    time: Option<BrpTimeResponse>,
}

struct Call {
    task: Task<Result<Value, BrpClientError>>,
    started: Instant,
}

impl GameLink {
    /// Lets the game that `command` starts write its address to `address_file`.
    pub fn new(command: &mut Command, address_file: &Path) -> io::Result<Self> {
        let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        match fs::remove_file(address_file) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        command
            .env(LAUNCH_REMOTE_VAR, address_file)
            .env(LAUNCH_REMOTE_TOKEN_VAR, &token);
        let now = Instant::now();
        Ok(Self {
            address_file: address_file.to_owned(),
            token,
            started: now,
            client: None,
            port: 0,
            requests: VecDeque::new(),
            call: None,
            next_status: now,
            time: None,
        })
    }

    /// Whether the time of the game stands still, or `None` if the game does not say it.
    pub fn is_paused(&self) -> Option<bool> {
        Some(self.time?.paused)
    }

    /// The port on this machine and the token that the game takes requests with.
    pub fn address(&self) -> Option<(u16, &str)> {
        self.client.is_some().then_some((self.port, &*self.token))
    }

    fn problem(&self) -> Option<&'static str> {
        match (&self.time, &self.client) {
            (Some(_), _) => None,
            _ if self.started.elapsed() < START_LIMIT => Some("The game is starting"),
            (None, Some(_)) => Some(NO_ANSWER),
            (None, None) => Some(NO_PLUGIN),
        }
    }

    fn update(&mut self) {
        if self.client.is_none() {
            let address = fs::read_to_string(&self.address_file).ok();
            let address = address.and_then(|text| text.trim().parse::<SocketAddr>().ok());
            let address = address.filter(|address| address.ip().is_loopback());
            self.port = address.map_or(0, |address| address.port());
            self.client =
                address.map(|address| BrpClient::localhost(address.port()).with_token(&self.token));
        }
        let Some(client) = &self.client else {
            return;
        };
        if let Some(call) = &mut self.call {
            match block_on(poll_once(&mut call.task)) {
                Some(Ok(answer)) if self.requests.is_empty() => {
                    self.time = serde_json::from_value(answer).ok();
                }
                Some(Ok(_)) => {}
                Some(Err(error)) => {
                    debug!("the game did not say its time: {error}");
                    self.time = None;
                }
                None if call.started.elapsed() > ANSWER_LIMIT => {
                    self.time = None;
                    self.requests.clear();
                }
                None => return,
            }
            self.call = None;
        }
        let now = Instant::now();
        let method = self
            .requests
            .pop_front()
            .or_else(|| (now >= self.next_status).then_some(BRP_TIME_STATUS));
        if let Some(method) = method {
            self.next_status = now + STATUS_INTERVAL;
            self.call = Some(Call {
                task: client.spawn_call(method, None),
                started: now,
            });
        }
    }

    fn set_paused(&mut self, paused: bool) {
        self.requests.push_back(match paused {
            true => BRP_TIME_PAUSE,
            false => BRP_TIME_RESUME,
        });
        if let Some(time) = &mut self.time {
            time.paused = paused;
        }
    }
}

pub fn follow_link(mut play: ResMut<Play>) {
    let is_running = play.state == PlayState::Playing;
    let play = play.bypass_change_detection();
    match &mut play.link {
        Some(link) if is_running => link.update(),
        Some(_) => play.link = None,
        None => {}
    }
}

/// Why the game cannot be paused or shown.
pub fn pause_problem(play: &Play) -> Option<&'static str> {
    match (play.state, &play.link) {
        (PlayState::Playing, Some(link)) => link.problem(),
        (PlayState::Playing, None) => Some(NO_FEATURE),
        (PlayState::Building, _) => Some("The game is being built"),
        (PlayState::Stopping, _) => Some("The game is ending"),
        (PlayState::Stopped | PlayState::Crashed, _) => Some(NOT_RUNNING),
    }
}

/// Pauses the time of the running game, or lets it run again.
pub struct PauseGame;

impl Operation for PauseGame {
    const ID: &'static str = "game.pause";
    const LABEL: &'static str = "Pause";
    const DESCRIPTION: &'static str = "Stops the time of the game, or lets it run again";
    const PARAMETERS: &'static [OperationParam] = &[OperationParam::new::<bool>(
        "paused",
        "Whether time stands still. The other state than now if it is left out",
    )
    .optional()];

    fn system() -> OperationSystem {
        OperationSystem::new(
            |InRef(args): InRef<OperationArgs>, mut play: ResMut<Play>| {
                let Some(link) = &mut play.link else {
                    return OperationOutcome::Canceled;
                };
                let is_paused = link.is_paused() == Some(true);
                let paused = args.get::<bool>("paused").copied().unwrap_or(!is_paused);
                link.set_paused(paused);
                OperationOutcome::Finished
            },
        )
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(AvailabilitySystem::new(
            |_: InRef<OperationArgs>, play: Res<Play>| pause_problem(&play).is_none(),
        ))
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(ReasonSystem::new(
            |_: InRef<OperationArgs>, play: Res<Play>| pause_problem(&play).map(str::to_owned),
        ))
    }
}

/// Lets the time of the paused game run for one frame.
pub struct StepGame;

impl Operation for StepGame {
    const ID: &'static str = "game.step";
    const LABEL: &'static str = "Next Frame";
    const DESCRIPTION: &'static str = "Runs one frame of the paused game";

    fn system() -> OperationSystem {
        OperationSystem::new(|_: InRef<OperationArgs>, mut play: ResMut<Play>| {
            let Some(link) = &mut play.link else {
                return OperationOutcome::Canceled;
            };
            link.requests.push_back(BRP_TIME_STEP);
            OperationOutcome::Finished
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(AvailabilitySystem::new(
            |_: InRef<OperationArgs>, play: Res<Play>| {
                pause_problem(&play).is_none() && play.is_paused()
            },
        ))
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(ReasonSystem::new(
            |_: InRef<OperationArgs>, play: Res<Play>| {
                Some(
                    pause_problem(&play)
                        .unwrap_or("The game is not paused")
                        .to_owned(),
                )
            },
        ))
    }
}
