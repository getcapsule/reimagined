use super::MediaSource;
use std::{
    io::{self, Read, Seek, SeekFrom},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc::{self, Receiver, Sender, SyncSender, TrySendError},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

const CHUNK: usize = 256 * 1024;
enum Command {
    Seek { generation: u64, position: u64 },
    Stop,
}
struct Chunk {
    generation: u64,
    start: u64,
    data: io::Result<Vec<u8>>,
}

pub(super) struct ReadAhead {
    commands: Sender<Command>,
    chunks: Mutex<Receiver<Chunk>>,
    generation: u64,
    position: u64,
    length: Option<u64>,
    seekable: bool,
    start: u64,
    bytes: Vec<u8>,
    failed: Option<(io::ErrorKind, String)>,
    cancelled: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}
impl ReadAhead {
    #[cfg(test)]
    pub(super) fn new(source: Box<dyn MediaSource>) -> io::Result<Self> {
        Self::with_cancellation(source, Arc::default())
    }

    pub(super) fn with_cancellation(
        mut source: Box<dyn MediaSource>,
        cancelled: Arc<AtomicBool>,
    ) -> io::Result<Self> {
        let position = source.stream_position()?;
        let length = source.byte_len();
        let seekable = source.is_seekable();
        let (commands, inbox) = mpsc::channel();
        let (sender, chunks) = mpsc::sync_channel(2);
        let worker = thread::Builder::new()
            .name("capsule-stream-buffer".into())
            .spawn(move || prefetch(source, position, inbox, sender))?;
        Ok(Self {
            commands,
            chunks: Mutex::new(chunks),
            generation: 0,
            position,
            length,
            seekable,
            start: position,
            bytes: Vec::new(),
            failed: None,
            cancelled,
            worker: Some(worker),
        })
    }
}
impl Drop for ReadAhead {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Stop);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
impl Read for ReadAhead {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() || self.length.is_some_and(|length| self.position >= length) {
            return Ok(0);
        }
        loop {
            if self.cancelled.load(Relaxed) {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "Playback changed",
                ));
            }
            if self.position >= self.start && self.position - self.start < self.bytes.len() as u64 {
                let offset = (self.position - self.start) as usize;
                let size = out.len().min(self.bytes.len() - offset);
                out[..size].copy_from_slice(&self.bytes[offset..offset + size]);
                self.position += size as u64;
                return Ok(size);
            }
            if let Some((kind, message)) = &self.failed {
                return Err(io::Error::new(*kind, message.clone()));
            }
            let chunk = match self
                .chunks
                .get_mut()
                .map_err(|_| io::Error::other("Stream buffer failed"))?
                .recv_timeout(Duration::from_millis(25))
            {
                Ok(chunk) => chunk,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(io::Error::new(
                        io::ErrorKind::BrokenPipe,
                        "Stream buffer stopped",
                    ));
                }
            };
            if chunk.generation != self.generation {
                continue;
            }
            if chunk.start != self.position {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Stream buffer position changed",
                ));
            }
            match chunk.data {
                Ok(bytes) if bytes.is_empty() => {
                    self.length = Some(self.position);
                    return Ok(0);
                }
                Ok(bytes) => {
                    self.bytes = bytes;
                    self.start = chunk.start;
                }
                Err(error) => {
                    self.failed = Some((error.kind(), error.to_string()));
                    return Err(error);
                }
            }
        }
    }
}
impl Seek for ReadAhead {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        let target = match from {
            SeekFrom::Start(target) => i128::from(target),
            SeekFrom::Current(delta) => i128::from(self.position) + i128::from(delta),
            SeekFrom::End(delta) => {
                i128::from(
                    self.length
                        .ok_or_else(|| io::Error::other("Unknown stream length"))?,
                ) + i128::from(delta)
            }
        };
        let target = u64::try_from(target)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "Invalid stream position"))?;
        if target == self.position {
            return Ok(target);
        }
        if target >= self.start
            && target - self.start <= self.bytes.len() as u64
            && self.failed.is_none()
        {
            self.position = target;
            return Ok(target);
        }
        self.generation = self.generation.wrapping_add(1);
        self.position = target;
        self.start = target;
        self.bytes.clear();
        self.failed = None;
        self.commands
            .send(Command::Seek {
                generation: self.generation,
                position: target,
            })
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "Stream buffer stopped"))?;
        Ok(target)
    }
}
impl MediaSource for ReadAhead {
    fn is_seekable(&self) -> bool {
        self.seekable
    }
    fn byte_len(&self) -> Option<u64> {
        self.length
    }
}
fn prefetch(
    mut source: Box<dyn MediaSource>,
    mut position: u64,
    commands: Receiver<Command>,
    chunks: SyncSender<Chunk>,
) {
    let mut generation = 0;
    let mut pending = None;
    let mut ended = false;
    let mut command = None;
    loop {
        let mut latest = command.take().or_else(|| commands.try_recv().ok());
        while let Ok(newer) = commands.try_recv() {
            latest = Some(newer);
        }
        match latest {
            Some(Command::Stop) => break,
            Some(Command::Seek {
                generation: next,
                position: target,
            }) => {
                generation = next;
                position = target;
                pending = None;
                ended = false;
                if let Err(error) = source.seek(SeekFrom::Start(target)) {
                    pending = Some(Chunk {
                        generation,
                        start: position,
                        data: Err(error),
                    });
                    ended = true;
                }
            }
            None => {}
        }
        if let Some(chunk) = pending.take() {
            match chunks.try_send(chunk) {
                Ok(()) => {}
                Err(TrySendError::Disconnected(_)) => break,
                Err(TrySendError::Full(chunk)) => {
                    pending = Some(chunk);
                    match commands.recv_timeout(Duration::from_millis(20)) {
                        Ok(next) => command = Some(next),
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                    }
                    continue;
                }
            }
        }
        if ended {
            match commands.recv() {
                Ok(next) => command = Some(next),
                Err(_) => break,
            }
            continue;
        }
        let mut bytes = vec![0; CHUNK];
        let result = source.read(&mut bytes).map(|size| {
            bytes.truncate(size);
            bytes
        });
        ended = !matches!(&result, Ok(bytes) if !bytes.is_empty());
        let start = position;
        if let Ok(bytes) = &result {
            position = position.saturating_add(bytes.len() as u64);
        }
        pending = Some(Chunk {
            generation,
            start,
            data: result,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Cursor, Read, Seek, SeekFrom},
        sync::mpsc,
        time::Duration,
    };
    const SIZE: usize = 256 * 1024;
    struct Observed {
        bytes: Cursor<Vec<u8>>,
        reads: mpsc::Sender<u64>,
        done: Option<mpsc::Sender<()>>,
    }
    impl Read for Observed {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            let _ = self.reads.send(self.bytes.position());
            self.bytes.read(out)
        }
    }
    impl Seek for Observed {
        fn seek(&mut self, from: SeekFrom) -> std::io::Result<u64> {
            self.bytes.seek(from)
        }
    }
    impl crate::audio::MediaSource for Observed {
        fn byte_len(&self) -> Option<u64> {
            Some(self.bytes.get_ref().len() as u64)
        }
        fn is_seekable(&self) -> bool {
            true
        }
    }
    impl Drop for Observed {
        fn drop(&mut self) {
            if let Some(done) = self.done.take() {
                let _ = done.send(());
            }
        }
    }
    fn fixture() -> (Observed, mpsc::Receiver<u64>, mpsc::Receiver<()>) {
        let (reads, received) = mpsc::channel();
        let (done, finished) = mpsc::channel();
        (
            Observed {
                bytes: Cursor::new((0..SIZE * 6).map(|index| (index % 251) as u8).collect()),
                reads,
                done: Some(done),
            },
            received,
            finished,
        )
    }
    #[test]
    fn next_ranges_arrive_before_the_current_range_is_consumed_and_memory_stays_bounded() {
        let (source, reads, done) = fixture();
        let buffered = ReadAhead::new(Box::new(source)).unwrap();
        assert_eq!(reads.recv_timeout(Duration::from_secs(2)).unwrap(), 0);
        assert_eq!(
            reads.recv_timeout(Duration::from_secs(2)).unwrap(),
            SIZE as u64
        );
        assert_eq!(
            reads.recv_timeout(Duration::from_secs(2)).unwrap(),
            SIZE as u64 * 2
        );
        assert!(reads.recv_timeout(Duration::from_millis(50)).is_err());
        drop(buffered);
        done.recv_timeout(Duration::from_secs(2)).unwrap();
    }
    #[test]
    fn seeking_discards_stale_ranges_and_preserves_bytes_and_eof() {
        let (source, _, _) = fixture();
        let mut buffered = ReadAhead::new(Box::new(source)).unwrap();
        let mut block = [0; 33];
        buffered.read_exact(&mut block).unwrap();
        assert_eq!(block, std::array::from_fn(|index| index as u8));
        let target = (SIZE * 4 + 7) as u64;
        buffered.seek(SeekFrom::Start(target)).unwrap();
        buffered.read_exact(&mut block).unwrap();
        assert_eq!(
            block,
            std::array::from_fn(|index| ((target + index as u64) % 251) as u8)
        );
        buffered.seek(SeekFrom::End(-33)).unwrap();
        buffered.read_exact(&mut block).unwrap();
        assert_eq!(
            block,
            std::array::from_fn(|index| ((SIZE * 6 - 33 + index) % 251) as u8)
        );
        assert_eq!(buffered.read(&mut block).unwrap(), 0);
        buffered.seek(SeekFrom::Start(0)).unwrap();
        buffered.read_exact(&mut block).unwrap();
        assert_eq!(block, std::array::from_fn(|index| index as u8));
        assert!(buffered.seek(SeekFrom::Current(-100)).is_err());
    }

    #[test]
    fn queued_audio_remains_readable_while_a_future_network_read_is_blocked() {
        struct Delayed {
            bytes: Cursor<Vec<u8>>,
            blocked: mpsc::Sender<()>,
            release: Mutex<mpsc::Receiver<()>>,
        }
        impl Read for Delayed {
            fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
                if self.bytes.position() == SIZE as u64 * 2 {
                    self.blocked.send(()).unwrap();
                    self.release.get_mut().unwrap().recv().unwrap();
                }
                self.bytes.read(out)
            }
        }
        impl Seek for Delayed {
            fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
                self.bytes.seek(from)
            }
        }
        impl MediaSource for Delayed {
            fn is_seekable(&self) -> bool {
                true
            }
            fn byte_len(&self) -> Option<u64> {
                Some(self.bytes.get_ref().len() as u64)
            }
        }
        let (blocked, waiting) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let mut buffered = ReadAhead::new(Box::new(Delayed {
            bytes: Cursor::new(vec![37; SIZE * 4]),
            blocked,
            release: Mutex::new(gate),
        }))
        .unwrap();
        waiting.recv_timeout(Duration::from_secs(2)).unwrap();
        let (consumed, completed) = mpsc::channel();
        let consumer = thread::spawn(move || {
            let mut bytes = vec![0; SIZE * 2];
            buffered.read_exact(&mut bytes).unwrap();
            consumed.send(bytes).unwrap();
        });
        let result = completed.recv_timeout(Duration::from_secs(2));
        release.send(()).unwrap();
        consumer.join().unwrap();
        assert_eq!(result.unwrap(), vec![37; SIZE * 2]);
    }

    #[test]
    fn buffered_decoding_matches_direct_decoding_including_seeks()
    -> Result<(), crate::audio::AudioError> {
        use crate::audio::{AudioError, AudioSource, Reader, Source};
        struct Buffered;
        impl AudioSource for Buffered {
            fn open_media(&self) -> Result<Box<dyn MediaSource>, AudioError> {
                Ok(Box::new(ReadAhead::new(Source::StereoCheck.open_media()?)?))
            }
            fn extension(&self) -> Option<&str> {
                Some("wav")
            }
        }
        fn decode(source: &dyn AudioSource, offset: Duration) -> Result<Vec<f32>, AudioError> {
            let mut reader = Reader::primed(source, offset)?.unwrap();
            let mut samples = Vec::new();
            loop {
                samples.extend_from_slice(reader.samples());
                if !reader.read()? {
                    return Ok(samples);
                }
            }
        }
        for offset in [Duration::ZERO, Duration::from_millis(350)] {
            let expected = decode(&Source::StereoCheck, offset)?;
            assert!(!expected.is_empty());
            assert_eq!(decode(&Buffered, offset)?, expected);
        }
        Ok(())
    }
}
