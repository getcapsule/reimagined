mod convert;
mod decode;
mod equalizer;
mod http;
mod imported;
mod output;
mod producer;
mod readahead;
mod sequence;
mod source;
#[cfg(test)]
mod tests;

use convert::Converter;
use decode::Reader;
use equalizer::EqualizerParams;
pub use equalizer::{EQUALIZER_BANDS_HZ, EQUALIZER_MAX_GAIN_DB, EqualizerSettings};
pub use imported::ImportedSource;
use output::Output;
pub use output::OutputDevice;
use producer::{Decode, DecoderPool, Producer};
use sequence::Block;
pub use source::{AudioSource, MediaSource, Source, YouTubeSource};
use std::{
    cell::Cell,
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering::Relaxed},
        mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum AudioError {
    #[error("Could not read audio: {0}")]
    Io(#[from] std::io::Error),
    #[error("Could not decode the track: {0}")]
    Decode(#[from] symphonia::core::errors::Error),
    #[error("{0}")]
    Unsupported(&'static str),
    #[error("The selected audio output is unavailable")]
    DeviceUnavailable,
    #[error("Could not enumerate outputs: {0}")]
    Devices(#[from] cpal::DevicesError),
    #[error("Could not configure the output: {0}")]
    Config(#[from] cpal::DefaultStreamConfigError),
    #[error("Could not open the output: {0}")]
    Stream(#[from] cpal::BuildStreamError),
    #[error("Could not start playback: {0}")]
    Play(#[from] cpal::PlayStreamError),
    #[error("Could not pause playback: {0}")]
    Pause(#[from] cpal::PauseStreamError),
    #[error("Could not configure the resampler: {0}")]
    Resampler(#[from] rubato::ResamplerConstructionError),
    #[error("Could not resample the track: {0}")]
    Convert(#[from] rubato::ResampleError),
    #[error("The playback worker stopped")]
    Disconnected,
}

#[derive(Debug, Clone, Copy)]
pub struct TrackInfo {
    pub input_rate: u32,
    pub input_channels: usize,
    pub output_rate: u32,
    pub output_channels: usize,
    pub duration: Option<Duration>,
}

#[derive(Debug)]
pub enum Event {
    Ready(TrackInfo),
    Advanced {
        frame: u64,
        info: TrackInfo,
    },
    /// Index relative to the first source in this playback request.
    Skipped {
        index: usize,
        error: AudioError,
    },
    NextFailed(AudioError),
    Ended,
    Failed(AudioError),
}

#[derive(Default)]
struct Meters {
    rate: AtomicU32,
    frames: AtomicU64,
    tail_ms: AtomicU64,
    volume: AtomicU8,
    device_failed: AtomicBool,
}

pub struct Playback {
    events: Receiver<Event>,
    meters: Arc<Meters>,
    origin: Cell<(u64, Duration)>,
}

impl Playback {
    pub fn poll(&self) -> Result<Option<Event>, AudioError> {
        match self.events.try_recv() {
            Ok(event) => {
                if let Event::Advanced { frame, .. } = &event {
                    self.origin.set((*frame, Duration::ZERO));
                }
                if matches!(event, Event::Skipped { index: 0, .. }) {
                    self.origin.set((0, Duration::ZERO));
                }
                Ok(Some(event))
            }
            Err(mpsc::TryRecvError::Empty) => Ok(None),
            Err(mpsc::TryRecvError::Disconnected) => Err(AudioError::Disconnected),
        }
    }

    pub fn position(&self) -> Duration {
        let output_rate = self.meters.rate.load(Relaxed);
        let (frame, offset) = self.origin.get();
        if output_rate == 0 {
            return offset;
        }
        offset
            + Duration::from_secs_f64(
                self.meters.frames.load(Relaxed).saturating_sub(frame) as f64
                    / f64::from(output_rate),
            )
    }

    pub fn set_volume(&self, percent: u8) {
        self.meters.volume.store(percent.min(100), Relaxed);
    }
}

struct Open {
    sources: sequence::Sources,
    equalizer: Arc<EqualizerParams>,
    device: OutputDevice,
    offset: Duration,
    playing: bool,
    meters: Arc<Meters>,
    events: Sender<Event>,
}

#[derive(Default)]
enum Replacement {
    #[default]
    Keep,
    Open(Open),
    Stop,
}

#[derive(Default)]
struct Commands {
    replacement: Replacement,
    playing: Option<bool>,
}

#[derive(Clone)]
pub struct Player {
    commands: Arc<Mutex<Commands>>,
    wake: SyncSender<()>,
    equalizer: Arc<EqualizerParams>,
}

impl Player {
    pub fn new() -> Result<Self, AudioError> {
        let (wake, inbox) = mpsc::sync_channel(1);
        let commands = Arc::new(Mutex::new(Commands::default()));
        let shared = commands.clone();
        let decoders = DecoderPool::new()?;
        let equalizer = Arc::new(EqualizerParams::default());
        thread::Builder::new()
            .name("capsule-audio".into())
            .spawn(move || worker(inbox, &shared, decoders))?;
        Ok(Self {
            commands,
            wake,
            equalizer,
        })
    }

    pub fn open(
        &self,
        source: impl AudioSource + 'static,
        device: OutputDevice,
        offset: Duration,
        playing: bool,
        volume: u8,
    ) -> Result<Playback, AudioError> {
        self.open_queue(std::iter::once(source), device, offset, playing, volume)
    }

    pub fn open_queue<S: AudioSource + 'static>(
        &self,
        sources: impl Iterator<Item = S> + Send + 'static,
        device: OutputDevice,
        offset: Duration,
        playing: bool,
        volume: u8,
    ) -> Result<Playback, AudioError> {
        let (events, receiver) = mpsc::channel();
        let meters = Arc::new(Meters::default());
        meters.volume.store(volume.min(100), Relaxed);
        let equalizer = Arc::clone(&self.equalizer);
        self.send(|commands| {
            commands.playing = None;
            commands.replacement = Replacement::Open(Open {
                sources: Box::new(sources.map(|source| Box::new(source) as Box<dyn AudioSource>)),
                equalizer,
                device,
                offset,
                playing,
                meters: Arc::clone(&meters),
                events,
            });
        })?;
        Ok(Playback {
            events: receiver,
            origin: Cell::new((0, offset)),
            meters,
        })
    }

    pub fn set_playing(&self, playing: bool) -> Result<(), AudioError> {
        self.send(|commands| commands.playing = Some(playing))
    }

    pub fn stop(&self) -> Result<(), AudioError> {
        self.send(|commands| {
            commands.replacement = Replacement::Stop;
            commands.playing = None;
        })
    }

    pub fn set_equalizer(&self, settings: &EqualizerSettings) {
        self.equalizer.set(settings);
    }

    pub fn equalizer_settings(&self) -> EqualizerSettings {
        self.equalizer.snapshot()
    }

    fn send(&self, update: impl FnOnce(&mut Commands)) -> Result<(), AudioError> {
        let mut commands = self.commands.lock().map_err(|_| AudioError::Disconnected)?;
        update(&mut commands);
        match self.wake.try_send(()) {
            Ok(()) | Err(mpsc::TrySendError::Full(_)) => Ok(()),
            Err(mpsc::TrySendError::Disconnected(_)) => Err(AudioError::Disconnected),
        }
    }
}

struct Session {
    producer: Producer,
    equalizer: Arc<EqualizerParams>,
    device: OutputDevice,
    boundaries: VecDeque<(u64, TrackInfo)>,
    output: Option<Output>,
    pending: Vec<f32>,
    sent: usize,
    ending: Option<Event>,
    drain_since: Option<Instant>,
    meters: Arc<Meters>,
    events: Sender<Event>,
    playing: bool,
    started: bool,
}

enum Progress {
    More,
    Wait(Duration),
    Finished(Event),
}

impl Session {
    fn open(request: Open, decoders: &DecoderPool) -> Self {
        let producer = decoders.submit(request.sources, request.offset, request.events.clone());
        Self {
            producer,
            equalizer: request.equalizer,
            device: request.device,
            boundaries: VecDeque::new(),
            output: None,
            pending: Vec::new(),
            sent: 0,
            ending: None,
            drain_since: None,
            meters: request.meters,
            events: request.events,
            playing: request.playing,
            started: false,
        }
    }

    fn set_playing(&mut self, playing: bool) -> Result<(), AudioError> {
        self.playing = playing;
        if !playing
            && self.started
            && let Some(output) = &self.output
        {
            output.pause()?;
            self.started = false;
            self.drain_since = None;
        }
        Ok(())
    }

    fn prepare(&mut self) -> Result<Progress, AudioError> {
        match self.producer.blocks.try_recv() {
            Ok(Decode::Prepared) => {
                let output = Output::new(
                    &self.device,
                    self.meters.clone(),
                    Arc::clone(&self.equalizer),
                )?;
                self.meters.rate.store(output.rate, Relaxed);
                self.producer
                    .format
                    .try_send((output.rate, output.channels))
                    .map_err(|_| AudioError::Disconnected)?;
                self.output = Some(output);
                Ok(Progress::More)
            }
            Ok(Decode::Empty) => Ok(Progress::Finished(Event::Ended)),
            Ok(Decode::Failed(error)) => Err(error),
            Err(TryRecvError::Empty) => Ok(Progress::Wait(Duration::from_millis(10))),
            _ => Err(AudioError::Disconnected),
        }
    }

    fn pump(&mut self) -> Result<Progress, AudioError> {
        let Some(output) = &mut self.output else {
            return self.prepare();
        };
        if self.meters.device_failed.load(Relaxed) {
            return Err(AudioError::DeviceUnavailable);
        }
        let played = self.meters.frames.load(Relaxed);
        while self
            .boundaries
            .front()
            .is_some_and(|(frame, _)| *frame <= played)
        {
            if let Some((frame, info)) = self.boundaries.pop_front() {
                let _ = self.events.send(Event::Advanced { frame, info });
            }
        }
        if !self.playing && self.producer.ready {
            return Ok(Progress::Wait(Duration::from_millis(500)));
        }
        if self.playing {
            self.sent += output.write(&self.pending[self.sent..]);
            if self.sent > 0 && !self.started {
                output.start()?;
                self.started = true;
            }
        }
        if self.sent < self.pending.len() {
            return Ok(Progress::Wait(Duration::from_millis(10)));
        }
        if self.ending.is_some() {
            if output.drained(&self.meters) {
                let drained = self.drain_since.get_or_insert_with(Instant::now);
                if drained.elapsed() >= Duration::from_millis(self.meters.tail_ms.load(Relaxed))
                    && let Some(end) = self.ending.take()
                {
                    return Ok(Progress::Finished(end));
                }
            }
            return Ok(Progress::Wait(Duration::from_millis(10)));
        }
        match self.producer.blocks.try_recv() {
            Ok(Decode::Ready(info)) => {
                self.producer.ready = true;
                let _ = self.events.send(Event::Ready(info));
            }
            Ok(Decode::Block(pcm, block)) => {
                self.producer
                    .recycle(std::mem::replace(&mut self.pending, pcm));
                self.sent = 0;
                match block {
                    Block::Audio => {}
                    Block::Boundary { frame, info } => self.boundaries.push_back((frame, info)),
                    Block::End => self.ending = Some(Event::Ended),
                    Block::NextFailed(error) => self.ending = Some(Event::NextFailed(error)),
                }
            }
            Ok(Decode::Failed(error)) => return Err(error),
            Err(TryRecvError::Empty) => return Ok(Progress::Wait(Duration::from_millis(10))),
            _ => return Err(AudioError::Disconnected),
        }
        Ok(Progress::More)
    }
}

fn worker(inbox: Receiver<()>, commands: &Mutex<Commands>, decoders: DecoderPool) {
    let mut session: Option<Session> = None;
    loop {
        let Ok(mut commands) = commands.lock() else {
            break;
        };
        let Commands {
            replacement,
            playing,
        } = std::mem::take(&mut *commands);
        drop(commands);
        match replacement {
            Replacement::Keep => {}
            Replacement::Stop => session = None,
            Replacement::Open(request) => {
                drop(session.take());
                session = Some(Session::open(request, &decoders));
            }
        }
        let wait = if let Some(active) = &mut session {
            let progress = playing
                .map_or(Ok(()), |playing| active.set_playing(playing))
                .and_then(|()| active.pump());
            match progress {
                Ok(Progress::More) => Duration::ZERO,
                Ok(Progress::Wait(delay)) => delay,
                Ok(Progress::Finished(event)) => {
                    let _ = active.events.send(event);
                    session = None;
                    continue;
                }
                Err(error) => {
                    let _ = active.events.send(Event::Failed(error));
                    session = None;
                    continue;
                }
            }
        } else {
            Duration::from_secs(60 * 60)
        };
        if matches!(
            inbox.recv_timeout(wait),
            Err(RecvTimeoutError::Disconnected)
        ) {
            break;
        }
    }
}
