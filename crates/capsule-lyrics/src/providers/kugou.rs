use crate::{Candidate, Error, Provider, ProviderFuture, ProviderId, Request, Track, Transport};
use base64::Engine as _;
use std::sync::Arc;

pub(super) struct Kugou {
    id: ProviderId,
    http: Arc<dyn Transport>,
}
impl Kugou {
    pub(super) fn new(http: Arc<dyn Transport>) -> Result<Self, Error> {
        Ok(Self {
            id: ProviderId::new("kugou")?,
            http,
        })
    }
    async fn lookup(&self, track: &Track) -> Result<Vec<Candidate>, Error> {
        let mut request = Request::new("https://lyrics.kugou.com/search")?;
        request
            .url
            .query_pairs_mut()
            .append_pair("ver", "1")
            .append_pair("man", "yes")
            .append_pair("client", "pc")
            .append_pair("keyword", &format!("{} {}", track.title, track.artist))
            .append_pair("hash", "");
        if let Some(duration) = track.duration_ms {
            request
                .url
                .query_pairs_mut()
                .append_pair("duration", &duration.to_string());
        }
        let Some(value) = self.http.get(request).await? else {
            return Ok(Vec::new());
        };
        let records = value
            .get("candidates")
            .and_then(|v| v.as_array())
            .ok_or(Error::Invalid("KuGou search records"))?;
        let candidates: Vec<_> = records
            .iter()
            .take(20)
            .filter_map(|v| {
                Some((
                    Candidate {
                        title: super::text(v, "song")?,
                        artist: super::text(v, "singer")?,
                        album: None,
                        duration_ms: v.get("duration").and_then(|v| v.as_u64()),
                        ..Default::default()
                    },
                    v,
                ))
            })
            .collect();
        let Some((mut candidate, value)) = super::best(candidates.into_iter(), track) else {
            return Ok(Vec::new());
        };
        let id = value
            .get("id")
            .filter(|v| v.is_string() || v.is_u64())
            .ok_or(Error::Invalid("KuGou lyric ID"))?;
        let id = id
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| id.to_string());
        let key = super::text(value, "accesskey").ok_or(Error::Invalid("KuGou lyric token"))?;
        let mut request = Request::new("https://lyrics.kugou.com/download")?;
        request
            .url
            .query_pairs_mut()
            .append_pair("ver", "1")
            .append_pair("client", "pc")
            .append_pair("id", &id)
            .append_pair("accesskey", &key)
            .append_pair("fmt", "lrc")
            .append_pair("charset", "utf8");
        let Some(value) = self.http.get(request).await? else {
            return Ok(Vec::new());
        };
        let content = value
            .get("content")
            .and_then(|s| s.as_str())
            .ok_or(Error::Invalid("KuGou content"))?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(content)
            .map_err(|_| Error::Invalid("KuGou base64"))?;
        if bytes.len() > crate::http::MAX_RESPONSE_BYTES {
            return Err(Error::TooLarge);
        }
        candidate.plain = None;
        candidate.synced =
            Some(String::from_utf8(bytes).map_err(|_| Error::Invalid("KuGou UTF-8"))?);
        Ok(vec![candidate])
    }
}
impl Provider for Kugou {
    fn id(&self) -> &ProviderId {
        &self.id
    }
    fn name(&self) -> &str {
        "KuGou"
    }
    fn fingerprint(&self) -> String {
        "kugou-direct-lrc-1".into()
    }
    fn fetch<'a>(&'a self, track: &'a Track) -> ProviderFuture<'a> {
        Box::pin(self.lookup(track))
    }
}
