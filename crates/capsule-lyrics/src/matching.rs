use crate::{Candidate, Document, Lyrics, Track, parse_lrc};

pub(crate) fn normalize(value: &str) -> String {
    icu_normalizer::ComposingNormalizer::new_nfkc()
        .normalize(value)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

impl Candidate {
    pub fn match_recording(&self, track: &Track) -> Result<(), Mismatch> {
        if track.title.trim().is_empty() || track.artist.trim().is_empty() {
            return Err(Mismatch::MissingMetadata);
        }
        if normalize(&self.title) != normalize(&track.title) {
            return Err(Mismatch::Title);
        }
        if normalize(&self.artist) != normalize(&track.artist) {
            return Err(Mismatch::Artist);
        }
        if let (Some(wanted), Some(actual)) = (&track.album, &self.album)
            && !wanted.trim().is_empty()
            && !actual.trim().is_empty()
            && normalize(wanted) != normalize(actual)
        {
            return Err(Mismatch::Album);
        }
        Ok(())
    }

    pub fn document(&self, track: &Track) -> Option<Document> {
        self.resolve(track).ok().flatten()
    }

    pub fn resolve(&self, track: &Track) -> Result<Option<Document>, crate::Error> {
        if self.match_recording(track).is_err() {
            return Ok(None);
        }
        let synced = self
            .synced
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(parse_lrc)
            .transpose();
        let can_sync = track
            .duration_ms
            .zip(self.duration_ms)
            .is_some_and(|(a, b)| a.abs_diff(b) <= 2000);
        let plain = self
            .plain
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned);
        let lyrics = match synced {
            Ok(Some(synced)) if can_sync => Lyrics::Synced(synced),
            _ if plain.is_some() => Lyrics::Plain(plain.unwrap_or_default().replace("\r\n", "\n")),
            Ok(Some(synced)) => Lyrics::Plain(synced.plain_text()),
            _ if self.instrumental => Lyrics::Instrumental,
            Err(error) => return Err(error),
            Ok(None) => return Ok(None),
        };
        Ok(Some(Document {
            title: self.title.clone(),
            artist: self.artist.clone(),
            album: self.album.clone(),
            duration_ms: self.duration_ms,
            lyrics,
        }))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mismatch {
    MissingMetadata,
    Title,
    Artist,
    Album,
}
