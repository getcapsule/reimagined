use crate::{Candidate, Error, Provider, ProviderFuture, ProviderId, Request, Track, Transport};
use std::sync::Arc;

pub(super) struct Lrclib {
    id: ProviderId,
    http: Arc<dyn Transport>,
}
impl Lrclib {
    pub(super) fn new(http: Arc<dyn Transport>) -> Result<Self, Error> {
        Ok(Self {
            id: ProviderId::new("lrclib")?,
            http,
        })
    }
    async fn lookup(&self, track: &Track) -> Result<Vec<Candidate>, Error> {
        let mut request = Request::new("https://lrclib.net/api/search")?;
        request
            .url
            .query_pairs_mut()
            .append_pair("track_name", &track.title)
            .append_pair("artist_name", &track.artist);
        if let Some(album) = &track.album {
            request
                .url
                .query_pairs_mut()
                .append_pair("album_name", album);
        }
        let Some(value) = self.http.get(request).await? else {
            return Ok(Vec::new());
        };
        let values = value
            .as_array()
            .ok_or(Error::Invalid("LRCLIB search records"))?;
        values
            .iter()
            .take(20)
            .map(|value| {
                Ok(Candidate {
                    title: super::text(value, "trackName").ok_or(Error::Invalid("LRCLIB title"))?,
                    artist: super::text(value, "artistName")
                        .ok_or(Error::Invalid("LRCLIB artist"))?,
                    album: super::text(value, "albumName"),
                    duration_ms: super::milliseconds(
                        value.get("duration").and_then(|n| n.as_f64()),
                        1000.,
                    ),
                    instrumental: value
                        .get("instrumental")
                        .and_then(|b| b.as_bool())
                        .unwrap_or(false),
                    plain: super::text(value, "plainLyrics"),
                    synced: super::text(value, "syncedLyrics"),
                })
            })
            .collect()
    }
}
impl Provider for Lrclib {
    fn id(&self) -> &ProviderId {
        &self.id
    }
    fn name(&self) -> &str {
        "LRCLIB"
    }
    fn fingerprint(&self) -> String {
        "lrclib-v1-search-1".into()
    }
    fn fetch<'a>(&'a self, track: &'a Track) -> ProviderFuture<'a> {
        Box::pin(self.lookup(track))
    }
}
