use crate::{Candidate, Error, Provider, ProviderFuture, ProviderId, Request, Track, Transport};
use std::sync::Arc;

pub(super) struct Netease {
    id: ProviderId,
    http: Arc<dyn Transport>,
}
impl Netease {
    pub(super) fn new(http: Arc<dyn Transport>) -> Result<Self, Error> {
        Ok(Self {
            id: ProviderId::new("netease")?,
            http,
        })
    }
    async fn lookup(&self, track: &Track) -> Result<Vec<Candidate>, Error> {
        let mut search = Request::new("https://music.163.com/api/search/get")?;
        search
            .url
            .query_pairs_mut()
            .append_pair("s", &format!("{} {}", track.title, track.artist))
            .append_pair("type", "1")
            .append_pair("limit", "20")
            .append_pair("offset", "0");
        let Some(value) = self.http.get(search).await? else {
            return Ok(Vec::new());
        };
        if let Some(code) = value.get("code").and_then(|c| c.as_u64())
            && code != 200
        {
            return Err(Error::Invalid("NetEase API status"));
        }
        let Some(songs) = value.pointer("/result/songs").and_then(|v| v.as_array()) else {
            if value.pointer("/result/songCount").and_then(|v| v.as_u64()) == Some(0) {
                return Ok(Vec::new());
            }
            return Err(Error::Invalid("NetEase search records"));
        };
        let records: Vec<_> = songs
            .iter()
            .take(20)
            .filter_map(|v| {
                let artists = v.get("artists").or_else(|| v.get("ar"))?.as_array()?;
                let candidate = Candidate {
                    title: super::text(v, "name")?,
                    artist: artists
                        .iter()
                        .filter_map(|a| a.get("name")?.as_str())
                        .collect::<Vec<_>>()
                        .join(" & "),
                    album: v
                        .pointer("/album/name")
                        .or_else(|| v.pointer("/al/name"))
                        .and_then(|s| s.as_str())
                        .map(str::to_owned),
                    duration_ms: v
                        .get("duration")
                        .or_else(|| v.get("dt"))
                        .and_then(|v| v.as_u64()),
                    ..Default::default()
                };
                Some((candidate, v.get("id")?.as_u64()?))
            })
            .collect();
        let Some((mut candidate, id)) = super::best(records.into_iter(), track) else {
            return Ok(Vec::new());
        };
        let mut request = Request::new("https://music.163.com/api/song/lyric/v1")?;
        request
            .url
            .query_pairs_mut()
            .append_pair("id", &id.to_string())
            .append_pair("cp", "false")
            .append_pair("lv", "0")
            .append_pair("kv", "0")
            .append_pair("tv", "0")
            .append_pair("rv", "0")
            .append_pair("yv", "0")
            .append_pair("ytv", "0")
            .append_pair("yrv", "0");
        let Some(value) = self.http.get(request).await? else {
            return Ok(Vec::new());
        };
        if value
            .get("code")
            .and_then(|c| c.as_u64())
            .is_some_and(|code| code != 200)
        {
            return Err(Error::Invalid("NetEase lyrics status"));
        }
        if value.get("uncollected").and_then(|v| v.as_bool()) == Some(true) {
            return Ok(Vec::new());
        }
        let word_timed = value
            .pointer("/yrc/lyric")
            .and_then(|value| value.as_str())
            .and_then(|input| super::yrc::enhanced_lrc(input).ok())
            .filter(|lrc| crate::parse_lrc(lrc).is_ok_and(|lyrics| lyrics.has_words()));
        if word_timed.is_none()
            && value
                .pointer("/lrc/lyric")
                .and_then(|v| v.as_str())
                .is_none()
            && value.get("nolyric").and_then(|v| v.as_bool()) != Some(true)
        {
            return Err(Error::Invalid("NetEase lyrics record"));
        }
        candidate.plain = None;
        candidate.synced = word_timed.or_else(|| {
            value
                .pointer("/lrc/lyric")
                .and_then(|s| s.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(str::to_owned)
        });
        candidate.instrumental = value
            .get("nolyric")
            .and_then(|b| b.as_bool())
            .unwrap_or(false);
        Ok(vec![candidate])
    }
}
impl Provider for Netease {
    fn id(&self) -> &ProviderId {
        &self.id
    }
    fn name(&self) -> &str {
        "NetEase Cloud Music"
    }
    fn fingerprint(&self) -> String {
        "netease-search-get-yrc-2".into()
    }
    fn fetch<'a>(&'a self, track: &'a Track) -> ProviderFuture<'a> {
        Box::pin(self.lookup(track))
    }
}
