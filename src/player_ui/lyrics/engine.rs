use capsule::lyrics::{Http, Mode, PlaybackId, Service, SourceInfo, State, Track};
use std::{fmt, sync::Arc};
use tokio::sync::{mpsc, watch};

#[derive(Debug, Clone)]
pub(super) struct Request {
    pub revision: u64,
    pub playback: PlaybackId,
    pub track: Option<Track>,
    pub mode: Mode,
    pub refresh: bool,
}

#[derive(Debug, Clone)]
pub(super) struct Snapshot {
    pub revision: u64,
    pub mode: Mode,
    pub sources: Vec<SourceInfo>,
    pub state: Option<State>,
    pub offset_ms: i64,
    pub error: Option<String>,
}

pub(in crate::player_ui) struct Controller {
    commands: mpsc::UnboundedSender<Request>,
    pub(super) snapshots: watch::Receiver<Snapshot>,
    task: tokio::task::JoinHandle<()>,
}

impl fmt::Debug for Controller {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LyricsController")
    }
}
impl Drop for Controller {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Controller {
    pub(super) async fn open() -> Result<Arc<Self>, String> {
        let directory = capsule::library::data_dir().map_err(|error| error.to_string())?;
        let mut service = Service::with_builtins(directory)
            .await
            .map_err(|error| error.to_string())?;
        if let Some(directory) = dirs::config_dir() {
            service
                .reload_configs(
                    directory.join("Capsule/lyrics/sources"),
                    Arc::new(Http::new().map_err(|error| error.to_string())?),
                )
                .await
                .map_err(|error| error.to_string())?;
        }
        Ok(Self::spawn(service))
    }

    pub(super) fn spawn(service: Service) -> Arc<Self> {
        let (commands, receiver) = mpsc::unbounded_channel();
        let (sender, snapshots) = watch::channel(Snapshot {
            revision: 0,
            mode: service.preferences().mode.clone(),
            sources: service.sources(),
            state: None,
            offset_ms: 0,
            error: None,
        });
        let task = tokio::spawn(run(service, receiver, sender));
        Arc::new(Self {
            commands,
            snapshots,
            task,
        })
    }

    pub(super) fn request(&self, request: Request) -> Result<(), String> {
        self.commands
            .send(request)
            .map_err(|_| "The lyrics worker stopped. Reopen lyrics to retry.".to_owned())
    }
}

async fn run(
    mut service: Service,
    mut commands: mpsc::UnboundedReceiver<Request>,
    sender: watch::Sender<Snapshot>,
) {
    let mut active: Option<watch::Receiver<capsule::lyrics::Update>> = None;
    let mut pending = None;
    loop {
        let request = if pending.is_some() {
            pending.take()
        } else if let Some(receiver) = &mut active {
            tokio::select! {
                request = commands.recv() => request,
                result = receiver.changed() => {
                    if result.is_ok() {
                        let state = receiver.borrow_and_update().state.clone();
                        sender.send_modify(|snapshot| snapshot.state = Some(state));
                    } else { active = None; }
                    continue;
                }
            }
        } else {
            commands.recv().await
        };
        let Some(mut request) = request else {
            break;
        };
        while let Ok(newer) = commands.try_recv() {
            request = newer;
        }
        service.cancel();
        active = None;
        sender.send_modify(|snapshot| {
            snapshot.revision = request.revision;
            snapshot.mode = request.mode.clone();
            snapshot.state = request.track.as_ref().map(|_| State::Loading);
            snapshot.offset_ms = 0;
            snapshot.error = None;
        });
        if service.preferences().mode != request.mode {
            let mut preferences = service.preferences().clone();
            preferences.mode = request.mode.clone();
            if let Err(error) = service.configure(preferences).await {
                sender.send_modify(|snapshot| {
                    snapshot.error = Some(format!("Could not save lyrics source: {error}"))
                });
            }
        }
        let Some(track) = request.track else {
            continue;
        };
        match service.offset(track.key.clone()).await {
            Ok(offset) => sender.send_modify(|snapshot| snapshot.offset_ms = offset),
            Err(error) => sender.send_modify(|snapshot| {
                snapshot.error = Some(format!("Could not read lyrics timing: {error}"))
            }),
        }
        if let Ok(newer) = commands.try_recv() {
            pending = Some(newer);
            continue;
        }
        let mut receiver = service.start(request.playback, track, request.mode, request.refresh);
        let state = receiver.borrow_and_update().state.clone();
        sender.send_modify(|snapshot| {
            snapshot.state = Some(state);
            snapshot.sources = service.sources();
        });
        active = Some(receiver);
    }
}
