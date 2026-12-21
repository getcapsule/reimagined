use super::{Entry, Error, Track, VideoId, Youtube, execute, http_client};
use crate::imports::model::Metadata;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashSet, sync::Arc, time::Duration};

#[derive(Debug)]
pub(super) struct CatalogSong(Track);
impl CatalogSong {
    pub(super) fn id(&self) -> &VideoId {
        &self.0.id
    }
}
#[derive(Deserialize)]
struct SongResults {
    extractor_key: String,
    webpage_url: String,
    #[serde(default)]
    entries: Vec<Option<Entry>>,
}
#[derive(Deserialize)]
struct PublicMetadata {
    author_name: String,
    thumbnail_url: String,
}
fn search_url(query: &str) -> reqwest::Url {
    let mut url =
        reqwest::Url::parse("https://music.youtube.com/search").expect("constant search URL");
    url.query_pairs_mut().append_pair("q", query.trim());
    url.set_fragment(Some("songs"));
    url
}
fn catalog(output: &str) -> Result<Vec<CatalogSong>, Error> {
    let result: SongResults = serde_json::from_str(output)?;
    let url = reqwest::Url::parse(&result.webpage_url).map_err(|_| {
        Error::Unavailable("YouTube Music returned an invalid song search URL.".into())
    })?;
    if result.extractor_key != "YoutubeMusicSearchURL"
        || url.scheme() != "https"
        || url.host_str() != Some("music.youtube.com")
        || url.path() != "/search"
        || url.fragment() != Some("songs")
    {
        return Err(Error::Unavailable(
            "Discover requires YouTube Music song results.".into(),
        ));
    }
    let mut seen = std::collections::HashSet::new();
    Ok(result
        .entries
        .into_iter()
        .flatten()
        .filter_map(Entry::track)
        .filter(|track| !track.title.trim().is_empty() && seen.insert(track.id.clone()))
        .map(CatalogSong)
        .collect())
}
pub(super) async fn search(
    provider: &Youtube,
    query: &str,
    limit: usize,
) -> Result<Vec<CatalogSong>, Error> {
    provider.prepare().await?;
    let output = execute(vec![
        "--flat-playlist".into(),
        "--playlist-end".into(),
        limit.clamp(1, 24).to_string(),
        search_url(query).into(),
    ])
    .await?;
    catalog(&output)
}
const SONGS_PARAMS: &str = "EgWKAQIIAWoKEAoQAxAEEAkQBQ==";

pub(super) async fn search_tracks(
    provider: &Youtube,
    query: &str,
    limit: usize,
) -> Result<Vec<Track>, Error> {
    match search_direct(provider, query, limit).await {
        Ok(tracks) => Ok(tracks),
        Err(error) => {
            if matches!(&error, Error::Http(http) if http.is_connect() || http.is_timeout()) {
                return Err(error);
            }
            let songs = search(provider, query, limit).await?;
            metadata(songs).await
        }
    }
}

async fn search_direct(provider: &Youtube, query: &str, limit: usize) -> Result<Vec<Track>, Error> {
    let config = provider.client_config().await?;
    let mut client = json!({
        "clientName": "WEB_REMIX",
        "clientVersion": config.version,
        "hl": "en",
        "gl": "US"
    });
    if let Some(visitor) = &config.visitor {
        client["visitorData"] = json!(visitor);
    }
    let body = json!({
        "context": {"client": client},
        "query": query.trim(),
        "params": SONGS_PARAMS
    });
    let mut request = http_client()
        .post("https://music.youtube.com/youtubei/v1/search?alt=json")
        .header("Origin", "https://music.youtube.com")
        .header("Content-Type", "application/json")
        .json(&body);
    if let Some(visitor) = &config.visitor {
        request = request.header("X-Goog-Visitor-Id", visitor);
    }
    let response = request.send().await?.error_for_status()?;
    parse_search(&response.text().await?, limit)
}

fn parse_search(output: &str, limit: usize) -> Result<Vec<Track>, Error> {
    let data: Value = serde_json::from_str(output)?;
    let sections = data
        .pointer("/contents/tabbedSearchResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::Unavailable("YouTube Music search returned no sections.".into()))?;
    let shelf = sections
        .iter()
        .filter_map(|section| section.get("musicShelfRenderer"))
        .find(|shelf| {
            runs_text(shelf.pointer("/title/runs"))
                .is_some_and(|title| title.trim().eq_ignore_ascii_case("Songs"))
        })
        .or_else(|| {
            sections
                .iter()
                .filter_map(|section| section.get("musicShelfRenderer"))
                .find(|shelf| shelf.get("contents").and_then(Value::as_array).is_some())
        })
        .ok_or_else(|| Error::Unavailable("YouTube Music search returned no song shelf.".into()))?;
    let items = shelf
        .get("contents")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::Unavailable("YouTube Music search returned no songs.".into()))?;
    let mut seen = HashSet::new();
    let mut tracks = Vec::new();
    for item in items {
        if tracks.len() >= limit.clamp(1, 24) {
            break;
        }
        let Some(track) = parse_search_item(item) else {
            continue;
        };
        if seen.insert(track.id.clone()) {
            tracks.push(track);
        }
    }
    Ok(tracks)
}

fn parse_search_item(item: &Value) -> Option<Track> {
    let renderer = item.get("musicResponsiveListItemRenderer")?;
    let id = renderer
        .pointer("/playlistItemData/videoId")
        .and_then(Value::as_str)
        .or_else(|| {
            renderer.pointer(
                "/flexColumns/0/musicResponsiveListItemFlexColumnRenderer/text/runs/0/navigationEndpoint/watchEndpoint/videoId",
            )?.as_str()
        })?
        .to_owned()
        .try_into()
        .ok()?;
    let columns = renderer.get("flexColumns")?.as_array()?;
    let title =
        runs_text(Some(columns.first()?.pointer(
            "/musicResponsiveListItemFlexColumnRenderer/text/runs",
        )?))?
        .trim()
        .to_owned();
    if title.is_empty() {
        return None;
    }
    let mut artist = String::new();
    let mut album = None;
    let mut duration = None;
    let mut plain = Vec::new();
    if let Some(runs) = columns
        .get(1)
        .and_then(|column| column.pointer("/musicResponsiveListItemFlexColumnRenderer/text/runs"))
        .and_then(Value::as_array)
    {
        for run in runs {
            let text = run
                .get("text")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or_default();
            if text.is_empty() || text == "\u{2022}" {
                continue;
            }
            let page_type = run
                .pointer(
                    "/navigationEndpoint/browseEndpoint/browseEndpointContextSupportedConfigs/browseEndpointContextMusicConfig/pageType",
                )
                .and_then(Value::as_str);
            match page_type {
                Some("MUSIC_PAGE_TYPE_ARTIST") => {
                    if artist.is_empty() {
                        artist = text.to_owned();
                    }
                }
                Some("MUSIC_PAGE_TYPE_ALBUM") => album = Some(text.to_owned()),
                _ => {
                    if let Some(seconds) = parse_clock(text) {
                        duration.get_or_insert(Duration::from_secs(seconds));
                    } else {
                        plain.push(text);
                    }
                }
            }
        }
    }
    if artist.is_empty() {
        artist = plain.first().copied().unwrap_or_default().to_owned();
    }
    if album.is_none() {
        album = plain.get(1).map(|value| (*value).to_owned());
    }
    if artist.is_empty() {
        return None;
    }
    let thumbnail = renderer
        .pointer("/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails")
        .and_then(Value::as_array)
        .and_then(|thumbs| {
            thumbs
                .iter()
                .max_by_key(|thumb| thumb["width"].as_u64().unwrap_or_default())
        })
        .and_then(|thumb| thumb["url"].as_str())
        .filter(|url| url.starts_with("https://"))
        .map(|url| enlarge_thumbnail(url, 544));
    Some(Track {
        id,
        title,
        artist,
        album,
        thumbnail,
        duration,
    })
}

fn runs_text(value: Option<&Value>) -> Option<String> {
    let mut text = String::new();
    for run in value?.as_array()? {
        text.push_str(run.get("text")?.as_str()?);
    }
    Some(text)
}

fn parse_clock(text: &str) -> Option<u64> {
    let mut parts = 0usize;
    let seconds = text.split(':').try_fold(0_u64, |total, part| {
        parts += 1;
        total.checked_mul(60)?.checked_add(part.parse().ok()?)
    })?;
    (parts >= 2 && seconds > 0 && seconds < 86_400).then_some(seconds)
}

fn enlarge_thumbnail(url: &str, side: u32) -> String {
    let Some(index) = url.find("=w") else {
        return url.to_owned();
    };
    let rest = &url[index + 2..];
    let Some(height) = rest.find("-h") else {
        return url.to_owned();
    };
    let after = &rest[height + 2..];
    let digits = after
        .find(|character: char| !character.is_ascii_digit())
        .unwrap_or(after.len());
    if digits == 0 {
        return url.to_owned();
    }
    format!("{}=w{side}-h{side}{}", &url[..index], &after[digits..])
}

fn enrich(mut song: CatalogSong, info: PublicMetadata) -> Result<Track, Error> {
    let artist = info
        .author_name
        .trim()
        .strip_suffix(" - Topic")
        .unwrap_or(info.author_name.trim());
    let url = reqwest::Url::parse(&info.thumbnail_url)
        .map_err(|_| Error::Unavailable("Invalid song artwork URL.".into()))?;
    if artist.is_empty() || url.scheme() != "https" {
        return Err(Error::Unavailable(
            "Song artist or artwork is unavailable.".into(),
        ));
    }
    if song.0.artist.trim().is_empty() {
        song.0.artist = artist.to_owned();
    }
    if !song
        .0
        .thumbnail
        .as_deref()
        .is_some_and(super::is_album_cover_url)
    {
        song.0.thumbnail = Some(info.thumbnail_url);
    }
    Ok(song.0)
}
async fn song_metadata(client: &reqwest::Client, song: CatalogSong) -> Result<Track, Error> {
    let mut response = client
        .get("https://www.youtube.com/oembed")
        .query(&[("url", song.id().url()), ("format", "json".to_owned())])
        .send()
        .await?
        .error_for_status()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if bytes.len() + chunk.len() > 64 * 1024 {
            return Err(Error::Unavailable(
                "Song metadata response is too large.".into(),
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    enrich(song, serde_json::from_slice(&bytes)?)
}
pub(super) async fn metadata(songs: Vec<CatalogSong>) -> Result<Vec<Track>, Error> {
    let client = http_client().clone();
    let slots = Arc::new(tokio::sync::Semaphore::new(6));
    let mut jobs = tokio::task::JoinSet::new();
    for (index, song) in songs.into_iter().enumerate() {
        let client = client.clone();
        let slots = slots.clone();
        jobs.spawn(async move {
            let _permit = slots
                .acquire_owned()
                .await
                .map_err(|e| Error::Unavailable(e.to_string()))?;
            song_metadata(&client, song)
                .await
                .map(|track| (index, track))
        });
    }
    let mut tracks = Vec::new();
    let mut last_error = None;
    while let Some(result) = jobs.join_next().await {
        match result {
            Ok(Ok(track)) => tracks.push(track),
            Ok(Err(error)) => last_error = Some(error),
            Err(error) => last_error = Some(Error::Unavailable(error.to_string())),
        }
    }
    if tracks.is_empty() {
        return Err(last_error.unwrap_or_else(|| {
            Error::Unavailable(
                "No songs could be loaded from YouTube Music. Refresh to retry.".into(),
            )
        }));
    }
    tracks.sort_by_key(|(index, _)| *index);
    Ok(tracks.into_iter().map(|(_, track)| track).collect())
}

pub(crate) async fn match_recording(
    provider: &Youtube,
    metadata: &Metadata,
) -> Result<Option<Track>, Error> {
    if metadata.title.trim().is_empty()
        || metadata
            .artists
            .iter()
            .all(|artist| artist.trim().is_empty())
    {
        return Ok(None);
    }
    let title = recording_title(&metadata.title, &metadata.artists);
    let query = format!("{} {title}", metadata.artists.join(" "));
    Ok(provider
        .search_music(&query, 8)
        .await?
        .into_iter()
        .find(|track| compatible(metadata, track)))
}

fn normalized(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}
pub(crate) fn compatible(metadata: &Metadata, track: &Track) -> bool {
    let artist = normalized(track.artist.trim_end_matches(" - Topic"));
    normalized(recording_title(&metadata.title, &metadata.artists)) == normalized(&track.title)
        && (metadata
            .artists
            .iter()
            .any(|value| !value.trim().is_empty() && normalized(value) == artist)
            || (!artist.is_empty() && normalized(&metadata.artists.join(" & ")) == artist))
        && metadata
            .duration_ms
            .zip(track.duration)
            .is_none_or(|(wanted, actual)| wanted.abs_diff(actual.as_millis() as u64) <= 3000)
}

fn recording_title<'a>(title: &'a str, artists: &[String]) -> &'a str {
    if let Some((artist, song)) = title.split_once(" - ")
        && !song.trim().is_empty()
        && artists
            .iter()
            .any(|value| normalized(value) == normalized(artist))
    {
        return song.trim();
    }
    title
}

#[cfg(test)]
mod tests {
    use super::*;
    fn result(extractor: &str, section: &str) -> String {
        serde_json::json!({
            "extractor_key": extractor,
            "webpage_url": format!("https://music.youtube.com/search?q=radiohead#{section}"),
            "entries": [
                {"id":"Xgaj5suTCgk","title":"Talk Show Host"},
                {"id":"dkOz9Ve2mio","title":"A Long Music Mix", "duration":1500},
                {"id":"Xgaj5suTCgk","title":"Duplicate"},
                {"id":"bad","title":"Not a song ID"},
                {"id":"PxOO8YkB_Og","title":"Unavailable", "availability":"private"}
            ]
        })
        .to_string()
    }
    #[test]
    fn only_the_music_songs_section_can_produce_catalog_songs() {
        let songs = catalog(&result("YoutubeMusicSearchURL", "songs")).unwrap();
        assert_eq!(songs.len(), 2);
        assert!(catalog(&result("YoutubeSearch", "songs")).is_err());
        for section in ["videos", "podcasts", "episodes", "albums", "playlists", ""] {
            assert!(catalog(&result("YoutubeMusicSearchURL", section)).is_err());
        }
        let mut wrong_host: serde_json::Value =
            serde_json::from_str(&result("YoutubeMusicSearchURL", "songs")).unwrap();
        wrong_host["webpage_url"] = "https://www.youtube.com/search?q=radiohead#songs".into();
        assert!(catalog(&wrong_host.to_string()).is_err());
    }
    #[test]
    fn direct_search_parses_song_metadata_and_enlarges_artwork() {
        let item = |id: &str, title: &str, artist: &str, album: &str, duration: &str| {
            serde_json::json!({
                "musicResponsiveListItemRenderer": {
                    "playlistItemData": {"videoId": id},
                    "flexColumns": [
                        {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": title}]}}},
                        {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [
                            {"text": artist, "navigationEndpoint": {"browseEndpoint": {"browseEndpointContextSupportedConfigs": {"browseEndpointContextMusicConfig": {"pageType": "MUSIC_PAGE_TYPE_ARTIST"}}}}},
                            {"text": " \u{2022} "},
                            {"text": album, "navigationEndpoint": {"browseEndpoint": {"browseEndpointContextSupportedConfigs": {"browseEndpointContextMusicConfig": {"pageType": "MUSIC_PAGE_TYPE_ALBUM"}}}}},
                            {"text": " \u{2022} "},
                            {"text": duration}
                        ]}}}
                    ],
                    "thumbnail": {"musicThumbnailRenderer": {"thumbnail": {"thumbnails": [
                        {"url": "https://yt3.googleusercontent.com/cover=w120-h120-l90-rj", "width": 120, "height": 120}
                    ]}}}
                }
            })
        };
        let response = serde_json::json!({
            "contents": {"tabbedSearchResultsRenderer": {"tabs": [{"tabRenderer": {"content": {"sectionListRenderer": {"contents": [{
                "musicShelfRenderer": {"title": {"runs": [{"text": "Songs"}]}, "contents": [
                    item("eYYfuqDTvC0", "I Might Be Wrong (Live)", "Radiohead", "I Might Be Wrong", "4:53"),
                    item("ZVgHPSyEIqk", "Let Down", "Radiohead", "OK Computer", "5:00"),
                    item("eYYfuqDTvC0", "Duplicate", "Radiohead", "I Might Be Wrong", "4:53")
                ]}
            }]}}}}]}}
        })
        .to_string();
        let tracks = parse_search(&response, 10).unwrap();
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].title, "I Might Be Wrong (Live)");
        assert_eq!(tracks[0].artist, "Radiohead");
        assert_eq!(tracks[0].album.as_deref(), Some("I Might Be Wrong"));
        assert_eq!(tracks[0].duration, Some(Duration::from_secs(293)));
        assert_eq!(
            tracks[0].thumbnail.as_deref(),
            Some("https://yt3.googleusercontent.com/cover=w544-h544-l90-rj")
        );
        assert_eq!(parse_search(&response, 1).unwrap().len(), 1);
        assert_eq!(parse_clock("1:02:03"), Some(3723));
    }
    #[test]
    fn user_queries_cannot_change_the_music_section() {
        let url = search_url(" Sade & podcasts#episodes ");
        assert_eq!(url.fragment(), Some("songs"));
        assert_eq!(url.query_pairs().count(), 1);
        assert_eq!(
            url.query_pairs().next().unwrap().1,
            "Sade & podcasts#episodes"
        );
    }
    #[test]
    fn real_metadata_populates_artist_and_cover_without_replacing_the_song_title() {
        let song = catalog(&result("YoutubeMusicSearchURL", "songs"))
            .unwrap()
            .remove(0);
        let track = enrich(
            song,
            PublicMetadata {
                author_name: "Radiohead - Topic".into(),
                thumbnail_url: "https://i.ytimg.com/vi/Xgaj5suTCgk/hqdefault.jpg".into(),
            },
        )
        .unwrap();
        assert_eq!(track.title, "Talk Show Host");
        assert_eq!(track.artist, "Radiohead");
        assert!(track.thumbnail.is_some());
        assert!(track.duration.is_none());
    }
    #[test]
    fn missing_artist_or_artwork_does_not_produce_a_discover_track() {
        for (author, url) in [
            ("", "https://example.test/art.jpg"),
            ("Artist", "not a URL"),
            ("Artist", "http://example.test/art.jpg"),
        ] {
            let song = catalog(&result("YoutubeMusicSearchURL", "songs"))
                .unwrap()
                .remove(0);
            assert!(
                enrich(
                    song,
                    PublicMetadata {
                        author_name: author.into(),
                        thumbnail_url: url.into()
                    }
                )
                .is_err()
            );
        }
    }
    #[test]
    #[ignore = "requires YouTube Music network and an audio output device"]
    fn live_catalog_track_keeps_stream_duration_and_seeking()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::audio::{Event, OutputDevice, Player, Source};
        use std::{thread, time::Instant};
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let tracks = runtime.block_on(async {
            let provider = Youtube::default();
            metadata(search(&provider, "Radiohead", 1).await?).await
        })?;
        let track = tracks.into_iter().next().ok_or("No catalog song")?;
        let player = Player::new()?;
        let playback = player.open(
            Source::YouTube(track.into()),
            OutputDevice::System,
            Duration::from_secs(17),
            false,
            0,
        )?;
        let deadline = Instant::now() + Duration::from_secs(65);
        loop {
            match playback.poll()? {
                Some(Event::Ready(info)) => {
                    assert!(
                        info.duration.is_some_and(|d| d > Duration::from_secs(17)),
                        "stream supplies the player duration"
                    );
                    break;
                }
                Some(Event::Failed(e) | Event::NextFailed(e)) => return Err(e.into()),
                _ => {}
            }
            assert!(Instant::now() < deadline, "catalog playback timed out");
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(playback.position(), Duration::from_secs(17));
        player.set_playing(true)?;
        let deadline = Instant::now() + Duration::from_secs(10);
        while playback.position() < Duration::from_secs(18) {
            assert!(Instant::now() < deadline, "catalog song did not advance");
            if let Some(Event::Failed(e)) = playback.poll()? {
                return Err(e.into());
            }
            thread::sleep(Duration::from_millis(20));
        }
        player.stop()?;
        Ok(())
    }
}
