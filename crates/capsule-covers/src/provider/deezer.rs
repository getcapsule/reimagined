use crate::config::USER_AGENT;
use crate::error::Error;
use reqwest::Client;
use serde_json::Value;

pub async fn search_album(
    http: &Client,
    title: &str,
    artist: &str,
    duration_ms: Option<u64>,
) -> Result<Option<String>, Error> {
    let query = format!("{} {}", title, artist);

    let response = http
        .get("https://api.deezer.com/search/album")
        .header("User-Agent", USER_AGENT)
        .query(&[("q", query.as_str())])
        .timeout(crate::config::REQUEST_TIMEOUT)
        .send()
        .await?;

    let status = response.status();
    if !status.is_success() {
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            return Err(Error::RateLimited(30));
        }
        return Err(Error::Http(status.as_u16()));
    }

    let bytes = response.bytes().await?;
    let res: Value = serde_json::from_slice(&bytes)?;

    if res["error"].is_object() {
        return Err(Error::Network);
    }

    let results = res["data"]
        .as_array()
        .ok_or_else(|| Error::Invalid("Deezer response format"))?;

    if results.is_empty() {
        return Ok(None);
    }

    for album in results {
        if let Some(cover_url) = album_cover_url(album, title, artist, duration_ms)? {
            return Ok(Some(cover_url));
        }
    }

    if let Some(album) = results.first()
        && let Some(url) = album["cover_medium"].as_str()
    {
        return Ok(Some(url.to_owned()));
    }

    Ok(None)
}

fn album_cover_url(
    album: &Value,
    search_title: &str,
    _search_artist: &str,
    search_duration: Option<u64>,
) -> Result<Option<String>, Error> {
    let title = album["title"]
        .as_str()
        .ok_or_else(|| Error::Invalid("Missing title"))?;

    let norm_title = normalize(title);
    let norm_search = normalize(search_title);

    if !norm_title.contains(&norm_search) && !norm_search.contains(&norm_title) {
        return Ok(None);
    }

    if let Some(duration) = search_duration {
        let album_duration = album["dbpedia"]["duration"].as_u64().unwrap_or(0);
        if album_duration > 0 {
            let diff = duration as i64 - album_duration as i64;
            if diff.abs() > 30_000 {
                return Ok(None);
            }
        }
    }

    Ok(album["cover_xl"]
        .as_str()
        .or_else(|| album["cover_big"].as_str())
        .map(|s| s.to_owned())
        .or_else(|| album["cover_medium"].as_str().map(|s| s.to_owned())))
}

fn normalize(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == ' ')
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_for_comparison() {
        assert_eq!(normalize("The Beatles"), "the beatles");
        assert_eq!(normalize("St. Vincent"), "st vincent");
        assert!(normalize("Hello, World!").contains("hello world"));
    }
}
