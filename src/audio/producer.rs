use super::{
    AudioError, Event, Reader, TrackInfo,
    sequence::{Block, Sequence, Sources},
};
use std::{
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc::{self, Receiver, Sender, SyncSender},
    },
    thread,
    time::Duration,
};

pub(super) enum Decode {
    Prepared,
    Ready(TrackInfo),
    Block(Vec<f32>, Block),
    Empty,
    Failed(AudioError),
}

pub(super) struct Producer {
    pub blocks: Receiver<Decode>,
    pub format: SyncSender<(u32, usize)>,
    pub ready: bool,
    spare: SyncSender<Vec<f32>>,
    cancelled: Arc<AtomicBool>,
}

impl Producer {
    pub fn recycle(&self, pcm: Vec<f32>) {
        let _ = self.spare.try_send(pcm);
    }
}

impl Drop for Producer {
    fn drop(&mut self) {
        self.cancelled.store(true, Relaxed);
    }
}

struct Job {
    sources: Sources,
    offset: Duration,
    events: Sender<Event>,
    blocks: SyncSender<Decode>,
    format: Receiver<(u32, usize)>,
    spare: Receiver<Vec<f32>>,
    cancelled: Arc<AtomicBool>,
}

#[derive(Default)]
struct Work {
    latest: Option<Job>,
    closed: bool,
}

#[derive(Default)]
pub(super) struct DecoderPool {
    state: Arc<(Mutex<Work>, Condvar)>,
}

impl DecoderPool {
    pub fn new() -> Result<Self, AudioError> {
        let pool = Self::default();
        // One spare worker lets a new source start while a cancelled read unwinds.
        for _ in 0..2 {
            let work = pool.state.clone();
            thread::Builder::new()
                .name("capsule-decoder".into())
                .spawn(move || run(&work))?;
        }
        Ok(pool)
    }

    pub fn submit(&self, sources: Sources, offset: Duration, events: Sender<Event>) -> Producer {
        let (send, blocks) = mpsc::sync_channel(2);
        let (format, output) = mpsc::sync_channel(1);
        let (spare, reuse) = mpsc::sync_channel(2);
        let cancelled = Arc::new(AtomicBool::new(false));
        let (state, wake) = self.state.as_ref();
        if let Ok(mut work) = state.lock() {
            work.latest = Some(Job {
                sources,
                offset,
                events,
                blocks: send,
                format: output,
                spare: reuse,
                cancelled: cancelled.clone(),
            });
            wake.notify_one();
        }
        Producer {
            blocks,
            format,
            ready: false,
            spare,
            cancelled,
        }
    }
}

impl Drop for DecoderPool {
    fn drop(&mut self) {
        let (state, wake) = self.state.as_ref();
        if let Ok(mut work) = state.lock() {
            work.closed = true;
            work.latest = None;
            wake.notify_all();
        }
    }
}

fn run((jobs, wake): &(Mutex<Work>, Condvar)) {
    while let Ok(state) = jobs.lock() {
        let Ok(mut state) = wake.wait_while(state, |work| !work.closed && work.latest.is_none())
        else {
            break;
        };
        let Some(job) = state.latest.take() else {
            break;
        };
        drop(state);
        if !job.cancelled.load(Relaxed) {
            let blocks = job.blocks.clone();
            if let Err(error) = decode(job) {
                let _ = blocks.send(Decode::Failed(error));
            }
        }
    }
}

fn decode(job: Job) -> Result<(), AudioError> {
    let Job {
        sources,
        offset,
        events,
        blocks,
        format,
        spare,
        cancelled,
    } = job;
    let mut readers = sources.enumerate().filter_map(move |(index, source)| {
        let position = if index == 0 { offset } else { Duration::ZERO };
        if cancelled.load(Relaxed) {
            return Some(Err(AudioError::Disconnected));
        }
        match Reader::primed_cancellable(source.as_ref(), position, cancelled.clone()) {
            Err(error @ AudioError::Io(_)) if !cancelled.load(Relaxed) => {
                if events.send(Event::Skipped { index, error }).is_err() {
                    return Some(Err(AudioError::Disconnected));
                }
                None
            }
            result => Some(result),
        }
    });
    let Some(first) = readers.next() else {
        let _ = blocks.send(Decode::Empty);
        return Ok(());
    };
    let Some(reader) = first? else {
        if readers.next().is_some() {
            return Err(AudioError::Unsupported(
                "Track contains no playable frames at this position",
            ));
        }
        let _ = blocks.send(Decode::Empty);
        return Ok(());
    };
    if blocks.send(Decode::Prepared).is_err() {
        return Ok(());
    }
    let Ok((rate, channels)) = format.recv() else {
        return Ok(());
    };
    let mut sequence = Sequence::new(reader, Box::new(readers), rate, channels)?;
    let mut pcm = Vec::new();
    let mut block = sequence.read(&mut pcm)?;
    if blocks.send(Decode::Ready(sequence.info())).is_err() {
        return Ok(());
    }
    loop {
        let done = matches!(block, Block::End | Block::NextFailed(_));
        if blocks.send(Decode::Block(pcm, block)).is_err() || done {
            return Ok(());
        }
        pcm = spare.try_recv().unwrap_or_default();
        block = sequence.read(&mut pcm)?;
    }
}
