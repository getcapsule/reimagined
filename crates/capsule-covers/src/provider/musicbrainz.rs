use crate::config::{REQUEST_TIMEOUT, USER_AGENT};
use crate::error::Error;
use reqwest::Client;
use serde_json::Value;
use std::time::Duration;

pub async fn find_release(
    http: &Client,
    title: &str,
    artist: &str,
) -> Result<(Option<String>, Option<String>), Error> {
    let query = format!(
        "recording:\"{}\" AND artist:\"{}\"",
        escape(title),
        escape(artist)
    );
    let mut backoff = Duration::from_secs(1);

    for attempt in 0..4 {
        let response = http
            .get("https://musicbrainz.org/ws/2/recording")
            .header("User-Agent", USER_AGENT)
            .query(&[
                ("query", query.as_str()),
                ("fmt", "json"),
                ("limit", "3"),
                ("inc", "releases"),
            ])
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await?;

        let status = response.status();
        if status == reqwest::StatusCode::SERVICE_UNAVAILABLE
            || status == reqwest::StatusCode::TOO_MANY_REQUESTS
        {
            if attempt < 3 {
                let delay = backoff;
                backoff = (backoff * 2).min(Duration::from_secs(30));
                tokio::time::sleep(delay).await;
                continue;
            }
            return Err(Error::Http(status.as_u16()));
        }
        if !status.is_success() {
            return Err(Error::Http(status.as_u16()));
        }

        let bytes = response.bytes().await?;
        let value: Value = serde_json::from_slice(&bytes)?;
        return Ok(ids(&value));
    }

    Err(Error::Network)
}

fn ids(value: &Value) -> (Option<String>, Option<String>) {
    let release = value["recordings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|recording| recording["releases"].as_array())
        .flatten()
        .next();
    let Some(release) = release else {
        return (None, None);
    };
    let release_id = release["id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .map(str::to_owned);
    let group_id = release["release-group"]["id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .map(str::to_owned);
    (group_id, release_id)
}

fn escape(value: &str) -> String {
    value.replace(['"', '\\'], " ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn extracts_release_and_group_ids_when_present() {
        let value = json!({"recordings": [{"releases": [{
            "id": "release-id",
            "release-group": {"id": "group-id"}
        }]}]});
        assert_eq!(
            ids(&value),
            (Some("group-id".into()), Some("release-id".into()))
        );
    }

    #[test]
    fn missing_releases_produce_no_ids() {
        assert_eq!(ids(&json!({"recordings": []})), (None, None));
        assert_eq!(
            ids(&json!({"recordings": [{"releases": [{}]}]})),
            (None, None)
        );
    }

    #[test]
    fn quotes_are_stripped_from_the_query_terms() {
        assert_eq!(escape("Say \"Hello\""), "Say  Hello ");
    }
}
