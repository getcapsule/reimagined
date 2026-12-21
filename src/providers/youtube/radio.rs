use super::{Error, Track, VideoId, Youtube, http_client, music};
use crate::imports::model::Metadata;
use serde_json::{Value, json};
use std::{collections::HashSet, time::Duration};

const ORIGIN: &str = "https://music.youtube.com";
const PAGE_TRACK_LIMIT: usize = 50;
const QUEUE: &str = "/tabRenderer/content/musicQueueRenderer/content/playlistPanelRenderer";
const VIDEO_TYPE: &str = "/navigationEndpoint/watchEndpoint/watchEndpointMusicSupportedConfigs/watchEndpointMusicConfig/musicVideoType";

#[derive(Debug, Clone)]
pub enum RadioSeed {
    Video(VideoId),
    Recording(Metadata),
}

#[derive(Debug, Clone)]
pub struct RadioCursor {
    seed: VideoId,
    version: String,
    visitor: Option<String>,
    token: String,
}

#[derive(Debug, Clone)]
pub struct RadioPage {
    pub tracks: Vec<Track>,
    pub next: Option<RadioCursor>,
}

impl Youtube {
    pub async fn radio(&self, seed: RadioSeed) -> Result<RadioPage, Error> {
        let seed = match seed {
            RadioSeed::Video(id) => id,
            RadioSeed::Recording(metadata) => {
                music::match_recording(self, &metadata)
                    .await?
                    .ok_or_else(|| Error::Unavailable("No matching radio seed.".into()))?
                    .id
            }
        };
        let config = self.client_config().await?;
        let client = client()?;
        RadioCursor {
            seed,
            version: config.version,
            visitor: config.visitor,
            token: String::new(),
        }
        .fetch(client)
        .await
    }
}

pub async fn album_cover(seed: &VideoId) -> Result<Option<String>, Error> {
    let client = client()?;
    let cursor = RadioCursor::start(seed.clone(), &client).await?;
    let data = cursor.request(&client).await?;
    if let Some(cover) = seed_cover(&data, seed) {
        return Ok(Some(cover.to_owned()));
    }
    let Some(album) = seed_album(&data, seed) else {
        return Ok(None);
    };
    let data = cursor
        .send(&client, "browse", json!({ "browseId": album }))
        .await?;
    Ok(album_header_cover(&data).map(str::to_owned))
}

impl RadioCursor {
    async fn start(seed: VideoId, client: &reqwest::Client) -> Result<Self, Error> {
        let response = client.get(ORIGIN).send().await?.error_for_status()?;
        let body = bounded_body(response).await?;
        let html = String::from_utf8_lossy(&body);
        let version = config(&html, "INNERTUBE_CLIENT_VERSION").ok_or_else(|| {
            Error::Unavailable("YouTube Music radio client is unavailable.".into())
        })?;
        Ok(Self {
            seed,
            version,
            visitor: config(&html, "VISITOR_DATA"),
            token: String::new(),
        })
    }

    pub async fn next(self) -> Result<RadioPage, Error> {
        self.fetch(client()?).await
    }

    async fn fetch(self, client: reqwest::Client) -> Result<RadioPage, Error> {
        let data = self.request(&client).await?;
        parse_page(&data, self)
    }

    async fn request(&self, client: &reqwest::Client) -> Result<Value, Error> {
        self.send(
            client,
            "next",
            json!({
                "videoId": self.seed.as_str(),
                "playlistId": format!("RDAMVM{}", self.seed.as_str()),
                "enablePersistentPlaylistPanel": true,
                "isAudioOnly": true,
                "tunerSettingValue": "AUTOMIX_SETTING_NORMAL",
                "watchEndpointMusicSupportedConfigs": {"watchEndpointMusicConfig": {
                    "hasPersistentPlaylistPanel": true,
                    "musicVideoType": "MUSIC_VIDEO_TYPE_ATV"
                }},
                "params": "wAEB"
            }),
        )
        .await
    }

    async fn send(
        &self,
        client: &reqwest::Client,
        endpoint: &str,
        mut body: Value,
    ) -> Result<Value, Error> {
        let mut request = client
            .post(format!("{ORIGIN}/youtubei/v1/{endpoint}?alt=json"))
            .header("Origin", ORIGIN)
            .header("Content-Type", "application/json");
        if let Some(visitor) = &self.visitor {
            request = request.header("X-Goog-Visitor-Id", visitor);
        }
        if endpoint == "next" && !self.token.is_empty() {
            request = request.query(&[("ctoken", &self.token), ("continuation", &self.token)]);
        }
        body["context"] = json!({"client": {
            "clientName": "WEB_REMIX",
            "clientVersion": self.version,
            "hl": "en"
        }, "user": {}});
        let response = request
            .body(body.to_string())
            .send()
            .await?
            .error_for_status()?;
        Ok(serde_json::from_slice(&bounded_body(response).await?)?)
    }
}

fn client() -> Result<reqwest::Client, Error> {
    Ok(http_client().clone())
}

async fn bounded_body(mut response: reqwest::Response) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if bytes.len() + chunk.len() > 2 * 1024 * 1024 {
            return Err(Error::Unavailable(
                "YouTube Music radio response is too large.".into(),
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn config(html: &str, key: &str) -> Option<String> {
    html.match_indices(&format!("\"{key}\""))
        .find_map(|(index, field)| {
            let value = html[index + field.len()..].trim_start().strip_prefix(':')?;
            serde_json::Deserializer::from_str(value)
                .into_iter::<String>()
                .next()?
                .ok()
                .filter(|value| !value.is_empty())
        })
}

fn playlist_panel(data: &Value) -> Option<&Value> {
    data
        .pointer("/continuationContents/playlistPanelContinuation")
        .or_else(|| {
            data.pointer("/contents/singleColumnMusicWatchNextResultsRenderer/tabbedRenderer/watchNextTabbedResultsRenderer/tabs")?
                .as_array()?
                .iter()
                .find_map(|tab| tab.pointer(QUEUE))
        })
}

fn panel_tracks(panel: &Value) -> impl Iterator<Item = &Value> {
    panel
        .get("contents")
        .or_else(|| panel.get("items"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|row| {
            row.get("playlistPanelVideoRenderer").or_else(|| {
                row.pointer(
                    "/playlistPanelVideoWrapperRenderer/primaryRenderer/playlistPanelVideoRenderer",
                )
            })
        })
}

fn seed_cover<'a>(data: &'a Value, seed: &VideoId) -> Option<&'a str> {
    panel_tracks(playlist_panel(data)?)
        .filter(|row| row["videoId"].as_str() == Some(seed.as_str()))
        .find_map(square_cover)
}

fn seed_album<'a>(data: &'a Value, seed: &VideoId) -> Option<&'a str> {
    panel_tracks(playlist_panel(data)?)
        .filter(|row| row["videoId"].as_str() == Some(seed.as_str()))
        .filter_map(|row| row.pointer("/longBylineText/runs")?.as_array())
        .flatten()
        .filter_map(|run| {
            run.pointer("/navigationEndpoint/browseEndpoint/browseId")?
                .as_str()
        })
        .find(|id| id.starts_with("MPRE"))
}

fn album_header_cover(data: &Value) -> Option<&str> {
    let responsive = data
        .pointer("/contents/twoColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents")?
        .as_array()?;
    responsive
        .iter()
        .filter_map(|row| row.get("musicResponsiveHeaderRenderer"))
        .find_map(|header| {
            [
                "/thumbnail/croppedSquareThumbnailRenderer/thumbnail/thumbnails",
                "/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails",
            ]
            .into_iter()
            .filter_map(|path| header.pointer(path))
            .find_map(square_thumbnail)
        })
}

fn square_cover(row: &Value) -> Option<&str> {
    square_thumbnail(row.pointer("/thumbnail/thumbnails")?)
}

fn square_thumbnail(thumbnails: &Value) -> Option<&str> {
    thumbnails
        .as_array()?
        .iter()
        .filter_map(|entry| {
            let url = entry["url"]
                .as_str()
                .filter(|url| super::is_album_cover_url(url))?;
            let width = entry["width"].as_u64().unwrap_or_default();
            let height = entry["height"].as_u64().unwrap_or_default();
            (width == height).then_some((width, url))
        })
        .max_by_key(|(width, _)| *width)
        .map(|(_, url)| url)
}

fn parse_page(data: &Value, cursor: RadioCursor) -> Result<RadioPage, Error> {
    let panel = playlist_panel(data)
        .ok_or_else(|| Error::Unavailable("YouTube Music returned no radio queue.".into()))?;
    let mut seen = HashSet::from([cursor.seed.clone()]);
    let tracks = panel_tracks(panel)
        .filter_map(song)
        .filter(|track| seen.insert(track.id.clone()))
        .take(PAGE_TRACK_LIMIT)
        .collect();
    let next = panel["continuations"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|item| {
            item.pointer("/nextRadioContinuationData/continuation")
                .or_else(|| item.pointer("/nextContinuationData/continuation"))?
                .as_str()
                .filter(|token| !token.is_empty() && *token != cursor.token)
        })
        .map(|token| RadioCursor {
            token: token.to_owned(),
            ..cursor
        });
    Ok(RadioPage { tracks, next })
}

fn song(row: &Value) -> Option<Track> {
    if !matches!(
        row.pointer(VIDEO_TYPE)?.as_str()?,
        "MUSIC_VIDEO_TYPE_ATV" | "MUSIC_VIDEO_TYPE_OMV"
    ) || row["unplayableText"].is_object()
    {
        return None;
    }
    let id = row["videoId"].as_str()?.to_owned().try_into().ok()?;
    let title = run_text(&row["title"])?;
    let artist = run_text(&row["shortBylineText"]).or_else(|| {
        row.pointer("/longBylineText/runs/0/text")?
            .as_str()
            .map(str::to_owned)
    })?;
    let thumbnail = square_cover(row)
        .or_else(|| row.pointer("/thumbnail/thumbnails")?.as_array()?.last()?["url"].as_str())
        .filter(|url| url.starts_with("https://"))
        .map(str::to_owned);
    let duration = run_text(&row["lengthText"]).and_then(|text| {
        let seconds = text.split(':').try_fold(0_u64, |total, unit| {
            total.checked_mul(60)?.checked_add(unit.parse().ok()?)
        })?;
        (seconds > 0 && seconds < 86_400).then(|| Duration::from_secs(seconds))
    });
    Some(Track {
        id,
        title,
        artist,
        album: None,
        thumbnail,
        duration,
    })
}

fn run_text(value: &Value) -> Option<String> {
    let text = value["runs"]
        .as_array()?
        .iter()
        .filter_map(|run| run["text"].as_str())
        .collect::<String>();
    (!text.trim().is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cursor() -> RadioCursor {
        RadioCursor {
            seed: "seed0000000".to_owned().try_into().unwrap(),
            version: "1.test".into(),
            visitor: None,
            token: String::new(),
        }
    }

    fn video(id: &str, kind: &str) -> Value {
        json!({
            "videoId": id,
            "title": {"runs": [{"text": "Song"}]},
            "shortBylineText": {"runs": [{"text": "Artist"}]},
            "lengthText": {"runs": [{"text": "3:07"}]},
            "navigationEndpoint": {"watchEndpoint": {"watchEndpointMusicSupportedConfigs": {
                "watchEndpointMusicConfig": {"musicVideoType": kind}
            }}}
        })
    }

    #[test]
    fn radio_queue_keeps_ranked_songs_and_continuation() {
        let panel = json!({
            "contents": [
                {"playlistPanelVideoRenderer": video("seed0000000", "MUSIC_VIDEO_TYPE_ATV")},
                {"playlistPanelVideoRenderer": video("podcast0000", "MUSIC_VIDEO_TYPE_PODCAST_EPISODE")},
                {"playlistPanelVideoRenderer": video("song0000001", "MUSIC_VIDEO_TYPE_ATV")},
                {"playlistPanelVideoRenderer": video("song0000001", "MUSIC_VIDEO_TYPE_OMV")},
                {"playlistPanelVideoWrapperRenderer": {"primaryRenderer": {
                    "playlistPanelVideoRenderer": video("song0000002", "MUSIC_VIDEO_TYPE_OMV")
                }}},
                {"playlistPanelVideoRenderer": video("video000000", "MUSIC_VIDEO_TYPE_UGC")}
            ],
            "continuations": [{"nextRadioContinuationData": {"continuation": "second-page"}}]
        });
        let data = json!({"contents": {"singleColumnMusicWatchNextResultsRenderer": {
            "tabbedRenderer": {"watchNextTabbedResultsRenderer": {"tabs": [
                {"tabRenderer": {"title": "Related"}},
                {"tabRenderer": {"content": {"musicQueueRenderer": {"content": {"playlistPanelRenderer": panel}}}}}
            ]}}
        }}});
        let page = parse_page(&data, cursor()).unwrap();
        let ids: Vec<_> = page.tracks.iter().map(|track| track.id.as_str()).collect();
        assert_eq!(ids, ["song0000001", "song0000002"]);
        assert_eq!(page.tracks[0].duration, Some(Duration::from_secs(187)));
        assert!(page.tracks[0].thumbnail.is_none());
        let next = page.next.unwrap();
        assert_eq!(next.token, "second-page");
        assert_eq!(next.seed, cursor().seed);

        let data = json!({"continuationContents": {"playlistPanelContinuation": {
            "items": [{"playlistPanelVideoRenderer": video("song0000003", "MUSIC_VIDEO_TYPE_ATV")}],
            "continuations": [{"nextRadioContinuationData": {"continuation": "second-page"}}]
        }}});
        let page = parse_page(&data, next).unwrap();
        assert_eq!(page.tracks[0].id.as_str(), "song0000003");
        assert!(page.next.is_none());
    }

    #[test]
    fn selects_square_album_art_from_the_exact_seed() {
        let data = json!({"continuationContents": {"playlistPanelContinuation": {"contents": [
            {"playlistPanelVideoRenderer": {"videoId": "song0000001", "thumbnail": {"thumbnails": [
                {"url": "https://lh3.googleusercontent.com/other=w512-h512", "width": 512, "height": 512}
            ]}}},
            {"playlistPanelVideoRenderer": {"videoId": "seed0000000", "thumbnail": {"thumbnails": [
                {"url": "https://lh3.googleusercontent.com/album=w60-h60", "width": 60, "height": 60},
                {"url": "https://lh3.googleusercontent.com/album=w512-h512", "width": 512, "height": 512},
                {"url": "https://lh3.googleusercontent.com/video=w720-h480", "width": 720, "height": 480}
            ]}}}
        ]}}});
        assert_eq!(
            seed_cover(&data, &cursor().seed),
            Some("https://lh3.googleusercontent.com/album=w512-h512")
        );
    }

    #[test]
    fn resolves_linked_album_art_when_the_seed_has_a_video_thumbnail() {
        let queue = json!({"continuationContents": {"playlistPanelContinuation": {"contents": [
            {"playlistPanelVideoRenderer": {"videoId": "other000000", "longBylineText": {"runs": [
                {"navigationEndpoint": {"browseEndpoint": {"browseId": "MPREb_other"}}}
            ]}}},
            {"playlistPanelVideoRenderer": {"videoId": "seed0000000", "longBylineText": {"runs": [
                {"navigationEndpoint": {"browseEndpoint": {"browseId": "UC_artist"}}},
                {"navigationEndpoint": {"browseEndpoint": {"browseId": "MPREb_album"}}}
            ]}}}
        ]}}});
        assert_eq!(seed_album(&queue, &cursor().seed), Some("MPREb_album"));
        let album = json!({"contents": {"twoColumnBrowseResultsRenderer": {"tabs": [
            {"tabRenderer": {"content": {"sectionListRenderer": {"contents": [
                {"musicResponsiveHeaderRenderer": {"thumbnail": {"croppedSquareThumbnailRenderer": {
                    "thumbnail": {"thumbnails": [
                        {"url": "https://lh3.googleusercontent.com/album=w512-h512", "width": 512, "height": 512}
                    ]}
                }}}}
            ]}}}}
        ]}}});
        assert_eq!(
            album_header_cover(&album),
            Some("https://lh3.googleusercontent.com/album=w512-h512")
        );
    }

    #[test]
    fn reads_public_client_config() {
        let html = r#"<script>ytcfg.set({"INNERTUBE_CLIENT_VERSION" : "1.test", "VISITOR_DATA":"visitor\u003d"});</script>"#;
        assert_eq!(
            config(html, "INNERTUBE_CLIENT_VERSION").as_deref(),
            Some("1.test")
        );
        assert_eq!(config(html, "VISITOR_DATA").as_deref(), Some("visitor="));
        assert_eq!(config(html, "AUTHORIZATION"), None);
    }

    #[tokio::test]
    #[ignore = "requires YouTube Music network"]
    async fn live_song_radio_returns_related_music() -> Result<(), Error> {
        let seed: VideoId = "u5CVsCnxyXg".to_owned().try_into().unwrap();
        let page = Youtube::default()
            .radio(RadioSeed::Video(seed.clone()))
            .await?;
        assert!(!page.tracks.is_empty());
        assert!(page.tracks.iter().all(|track| track.id != seed));
        Ok(())
    }
}
