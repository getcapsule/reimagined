use super::youtube::{self, Track};
use serde::Deserialize;
use std::time::Duration;

pub fn is_public_url(url: &str) -> bool {
    youtube::is_album_cover_url(url) || is_apple_url(url)
}

pub fn larger_catalog_url(url: &str) -> Option<String> {
    if !is_apple_url(url) {
        return None;
    }
    Some(format!(
        "{}/600x600bb.jpg",
        url.strip_suffix("/100x100bb.jpg")?
    ))
}

fn is_apple_url(source: &str) -> bool {
    reqwest::Url::parse(source).is_ok_and(|url| {
        url.scheme() == "https"
            && url
                .host_str()
                .is_some_and(|host| host.ends_with(".mzstatic.com"))
            && url.username().is_empty()
            && url.password().is_none()
            && url.port().is_none()
            && url.path() != "/"
    })
}

#[derive(Deserialize)]
struct Results {
    results: Vec<Song>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Song {
    kind: Option<String>,
    track_name: Option<String>,
    artist_name: Option<String>,
    track_time_millis: Option<u64>,
    artwork_url100: Option<String>,
}

pub async fn catalog_cover(track: &Track) -> Option<String> {
    if track.artist.trim().is_empty() || track.title.trim().is_empty() {
        return None;
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(4))
        .build()
        .ok()?;
    let artist = catalog_artist(&track.artist);
    let term = format!("{artist} {}", track.title);
    let mut response = client
        .get("https://itunes.apple.com/search")
        .query(&[
            ("term", term.as_str()),
            ("entity", "song"),
            ("country", "US"),
            ("limit", "12"),
        ])
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if bytes.len() + chunk.len() > 256 * 1024 {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    let results: Results = serde_json::from_slice(&bytes).ok()?;
    matching_cover(track, &results).map(str::to_owned)
}

fn matching_cover<'a>(track: &Track, results: &'a Results) -> Option<&'a str> {
    let title = normalized(&track.title);
    let artist = normalized(catalog_artist(&track.artist));
    if title.is_empty() || artist.is_empty() {
        return None;
    }
    results.results.iter().find_map(|song| {
        if song.kind.as_deref() != Some("song")
            || normalized(catalog_artist(song.artist_name.as_deref()?)) != artist
            || normalized(song.track_name.as_deref()?) != title
            || track.duration.is_some_and(|duration| {
                song.track_time_millis.is_none_or(|millis| {
                    duration.abs_diff(Duration::from_millis(millis)) > Duration::from_secs(5)
                })
            })
        {
            return None;
        }
        song.artwork_url100
            .as_deref()
            .filter(|url| is_apple_url(url))
    })
}

fn catalog_artist(artist: &str) -> &str {
    let artist = artist.trim().trim_end_matches(" - Topic");
    if artist.eq_ignore_ascii_case("osquinn") {
        return "quinn";
    }
    artist
}

fn normalized(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn osquinn_matches_the_same_recording_listed_as_quinn() {
        let track = Track {
            id: "0zbw2KJBRrA".to_owned().try_into().unwrap(),
            title: "i dont want that many friends in the first place".into(),
            artist: "osquinn".into(),
            thumbnail: None,
            duration: Some(Duration::from_secs(109)),
        };
        let results: Results = serde_json::from_str(r#"{"results":[
            {"kind":"song","trackName":"I Dont Want That Many Friends In the First Place","artistName":"quinn","trackTimeMillis":109000,"artworkUrl100":"https://is1-ssl.mzstatic.com/single/100x100bb.jpg"}
        ]}"#).unwrap();
        assert_eq!(catalog_artist(&track.artist), "quinn");
        assert_eq!(
            matching_cover(&track, &results),
            Some("https://is1-ssl.mzstatic.com/single/100x100bb.jpg")
        );
    }

    #[test]
    fn take_care_matches_the_drake_recording_and_uses_its_album_image() {
        let track = Track {
            id: "abcdefghijk".to_owned().try_into().unwrap(),
            title: "Take Care (feat. Rihanna)".into(),
            artist: "Drake - Topic".into(),
            thumbnail: None,
            duration: Some(Duration::from_secs(277)),
        };
        let results: Results = serde_json::from_str(r#"{"results":[
            {"kind":"song","trackName":"Take Care (feat. Rihanna)","artistName":"Someone Else","trackTimeMillis":277000,"artworkUrl100":"https://is1-ssl.mzstatic.com/wrong/100x100bb.jpg"},
            {"kind":"song","trackName":"Take Care (feat. Rihanna) [Mixed]","artistName":"Drake","trackTimeMillis":277000,"artworkUrl100":"https://is1-ssl.mzstatic.com/mix/100x100bb.jpg"},
            {"kind":"song","trackName":"Take Care (feat. Rihanna)","artistName":"Drake","trackTimeMillis":277000,"artworkUrl100":"https://is1-ssl.mzstatic.com/album/100x100bb.jpg"}
        ]}"#).unwrap();
        assert_eq!(
            matching_cover(&track, &results),
            Some("https://is1-ssl.mzstatic.com/album/100x100bb.jpg")
        );
    }
}
