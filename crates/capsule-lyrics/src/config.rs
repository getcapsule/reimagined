use crate::{Candidate, Error, Provider, ProviderFuture, ProviderId, Request, Track, Transport};
use reqwest::header::{HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashSet},
    hash::{Hash, Hasher},
    io::Read,
    path::Path,
    sync::Arc,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApiConfig {
    pub version: u32,
    pub id: ProviderId,
    pub name: String,
    pub endpoint: String,
    #[serde(default)]
    pub query: BTreeMap<String, String>,
    #[serde(default)]
    pub headers: BTreeMap<String, HeaderConfig>,
    pub response: ResponseMapping,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum HeaderConfig {
    Literal(String),
    Environment {
        env: String,
        #[serde(default)]
        prefix: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResponseMapping {
    #[serde(default)]
    pub records: String,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub duration: Option<String>,
    #[serde(default)]
    pub duration_unit: DurationUnit,
    pub instrumental: Option<String>,
    pub plain: Option<String>,
    pub synced: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DurationUnit {
    #[default]
    Seconds,
    Milliseconds,
}

impl ApiConfig {
    pub fn validate(&self) -> Result<(), Error> {
        if self.version != 1
            || matches!(self.id.as_str(), "lrclib" | "netease" | "kugou")
            || self.name.trim().is_empty()
        {
            return Err(Error::Config(
                "Invalid version, reserved ID, or empty source name".into(),
            ));
        }
        let request = Request::new(&self.endpoint)?;
        if request.url.scheme() != "https"
            || request.url.host_str().is_none()
            || !request.url.username().is_empty()
            || request.url.password().is_some()
            || request.url.fragment().is_some()
            || request.url.query().is_some()
            || self.endpoint.contains(['{', '}'])
        {
            return Err(Error::Config(
                "Endpoint must be a fixed HTTPS URL without credentials, query, or fragment".into(),
            ));
        }
        for pointer in [
            &self.response.records,
            &self.response.title,
            &self.response.artist,
        ]
        .into_iter()
        .chain(
            [
                &self.response.album,
                &self.response.duration,
                &self.response.instrumental,
                &self.response.plain,
                &self.response.synced,
            ]
            .into_iter()
            .filter_map(Option::as_ref),
        ) {
            if !valid_pointer(pointer) {
                return Err(Error::Config("Invalid JSON Pointer".into()));
            }
        }
        if self.response.title.is_empty()
            || self.response.artist.is_empty()
            || (self.response.plain.is_none()
                && self.response.synced.is_none()
                && self.response.instrumental.is_none())
        {
            return Err(Error::Config(
                "Response requires title, artist, and at least one lyrics field".into(),
            ));
        }
        for value in self.query.values() {
            let remaining = ["{title}", "{artist}", "{album}", "{duration}"]
                .into_iter()
                .fold(value.clone(), |text, token| text.replace(token, ""));
            if remaining.contains(['{', '}']) {
                return Err(Error::Config("Unknown query placeholder".into()));
            }
        }
        for name in self.headers.keys() {
            HeaderName::try_from(name.as_str())
                .map_err(|_| Error::Config("Invalid header name".into()))?;
            if matches!(
                name.to_ascii_lowercase().as_str(),
                "host" | "content-length" | "transfer-encoding" | "connection"
            ) {
                return Err(Error::Config("Transport-managed header".into()));
            }
        }
        Ok(())
    }

    pub fn provider(self, http: Arc<dyn Transport>) -> Result<Arc<dyn Provider>, Error> {
        self.validate()?;
        let mut hasher = std::hash::DefaultHasher::new();
        serde_json::to_vec(&self)?.hash(&mut hasher);
        let fingerprint = format!("json-api-v1-{:016x}", hasher.finish());
        Ok(Arc::new(Configured {
            config: self,
            http,
            fingerprint,
        }))
    }
}

struct Configured {
    config: ApiConfig,
    http: Arc<dyn Transport>,
    fingerprint: String,
}
impl Provider for Configured {
    fn id(&self) -> &ProviderId {
        &self.config.id
    }
    fn name(&self) -> &str {
        &self.config.name
    }
    fn fingerprint(&self) -> String {
        self.fingerprint.clone()
    }
    fn fetch<'a>(&'a self, track: &'a Track) -> ProviderFuture<'a> {
        Box::pin(async move {
            let mut request = Request::new(&self.config.endpoint)?;
            for (key, template) in &self.config.query {
                if let Some(value) = expand(template, track) {
                    request.url.query_pairs_mut().append_pair(key, &value);
                }
            }
            for (name, setting) in &self.config.headers {
                let text = match setting {
                    HeaderConfig::Literal(value) => value.clone(),
                    HeaderConfig::Environment { env, prefix } => format!(
                        "{prefix}{}",
                        std::env::var(env).map_err(|_| Error::MissingCredential(env.clone()))?
                    ),
                };
                let name = HeaderName::try_from(name.as_str())
                    .map_err(|_| Error::Config("Invalid header name".into()))?;
                let mut value = HeaderValue::try_from(text)
                    .map_err(|_| Error::Config("Invalid header value".into()))?;
                value.set_sensitive(true);
                request.headers.insert(name, value);
            }
            let Some(value) = self.http.get(request).await? else {
                return Ok(Vec::new());
            };
            self.config.response.candidates(&value)
        })
    }
}

impl ResponseMapping {
    fn candidates(&self, value: &Value) -> Result<Vec<Candidate>, Error> {
        let root = value
            .pointer(&self.records)
            .ok_or(Error::Invalid("Missing records pointer"))?;
        let records = match root {
            Value::Array(records) => records.as_slice(),
            Value::Object(_) => std::slice::from_ref(root),
            _ => return Err(Error::Invalid("Expected candidate object or array")),
        };
        records
            .iter()
            .take(20)
            .map(|record| {
                let title = string(record, Some(&self.title))?
                    .ok_or(Error::Invalid("Missing candidate title"))?;
                let artist = string(record, Some(&self.artist))?
                    .ok_or(Error::Invalid("Missing candidate artist"))?;
                let duration_ms = match self
                    .duration
                    .as_ref()
                    .and_then(|p| record.pointer(p))
                    .filter(|v| !v.is_null())
                {
                    Some(value) => Some(
                        crate::providers::milliseconds(
                            value.as_f64(),
                            match self.duration_unit {
                                DurationUnit::Seconds => 1000.,
                                DurationUnit::Milliseconds => 1.,
                            },
                        )
                        .ok_or(Error::Invalid("Invalid duration"))?,
                    ),
                    None => None,
                };
                let instrumental = match self
                    .instrumental
                    .as_ref()
                    .and_then(|p| record.pointer(p))
                    .filter(|v| !v.is_null())
                {
                    Some(value) => value
                        .as_bool()
                        .ok_or(Error::Invalid("Invalid instrumental flag"))?,
                    None => false,
                };
                Ok(Candidate {
                    title,
                    artist,
                    duration_ms,
                    instrumental,
                    album: string(record, self.album.as_deref())?,
                    plain: string(record, self.plain.as_deref())?,
                    synced: string(record, self.synced.as_deref())?,
                })
            })
            .collect()
    }
}

fn string(value: &Value, pointer: Option<&str>) -> Result<Option<String>, Error> {
    let Some(value) = pointer
        .and_then(|p| value.pointer(p))
        .filter(|v| !v.is_null())
    else {
        return Ok(None);
    };
    value
        .as_str()
        .map(|s| Some(s.to_owned()))
        .ok_or(Error::Invalid("Expected text field"))
}

fn expand(template: &str, track: &Track) -> Option<String> {
    if template.contains("{album}") && track.album.is_none()
        || template.contains("{duration}") && track.duration_ms.is_none()
    {
        return None;
    }
    let mut output = String::new();
    let mut remaining = template;
    while let Some((before, after)) = remaining.split_once('{') {
        output.push_str(before);
        let (key, tail) = after.split_once('}')?;
        match key {
            "title" => output.push_str(&track.title),
            "artist" => output.push_str(&track.artist),
            "album" => output.push_str(track.album.as_deref()?),
            "duration" => output.push_str(&format!("{}", track.duration_ms? as f64 / 1000.)),
            _ => return None,
        }
        remaining = tail;
    }
    output.push_str(remaining);
    Some(output)
}

fn valid_pointer(pointer: &str) -> bool {
    if !pointer.is_empty() && !pointer.starts_with('/') {
        return false;
    }
    let mut chars = pointer.chars();
    while let Some(ch) = chars.next() {
        if ch == '~' && !matches!(chars.next(), Some('0' | '1')) {
            return false;
        }
    }
    true
}

pub fn load_configs(directory: &Path) -> Result<Vec<ApiConfig>, Error> {
    if !directory.exists() {
        return Ok(Vec::new());
    }
    let mut paths: Vec<_> = std::fs::read_dir(directory)?
        .map(|entry| entry.map(|e| e.path()))
        .collect::<Result<_, _>>()?;
    paths.sort();
    let mut ids = HashSet::new();
    let mut configs = Vec::new();
    for path in paths
        .into_iter()
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
    {
        if configs.len() >= 128 {
            return Err(Error::Config("Too many custom source files".into()));
        }
        let mut bytes = Vec::new();
        std::fs::File::open(path)?
            .take(65537)
            .read_to_end(&mut bytes)?;
        if bytes.len() > 65536 {
            return Err(Error::TooLarge);
        }
        let config: ApiConfig = serde_json::from_slice(&bytes)?;
        config.validate()?;
        if !ids.insert(config.id.clone()) {
            return Err(Error::Config("Duplicate source ID".into()));
        }
        configs.push(config);
    }
    Ok(configs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_substitution_does_not_interpret_metadata_as_a_template() {
        let track = Track {
            key: crate::TrackKey::new("fixture"),
            title: "Song {artist}".into(),
            artist: "Artist".into(),
            album: None,
            duration_ms: None,
        };
        assert_eq!(expand("{title}", &track).unwrap(), "Song {artist}");
        assert_eq!(
            expand("{artist} / {title}", &track).unwrap(),
            "Artist / Song {artist}"
        );
    }

    #[tokio::test]
    async fn missing_credentials_and_bad_response_types_are_not_lyrics() {
        let mut config:ApiConfig=serde_json::from_value(serde_json::json!({
            "version":1,"id":"custom-test","name":"Test","endpoint":"https://example.invalid/lyrics",
            "headers":{"Authorization":{"env":"CAPSULE_LYRICS_TEST_MISSING_SECRET_482341","prefix":"Bearer "}},
            "response":{"title":"/title","artist":"/artist","plain":"/lyrics"}
        })).unwrap();
        let http = Arc::new(crate::provider_tests::Fixtures::new(vec![
            serde_json::json!({"title":"Yellow","artist":"Coldplay","lyrics":42}),
        ]));
        let query = Track {
            key: crate::TrackKey::new("fixture"),
            title: "Yellow".into(),
            artist: "Coldplay".into(),
            album: None,
            duration_ms: None,
        };
        let provider = config.clone().provider(http.clone()).unwrap();
        assert!(matches!(
            provider.fetch(&query).await,
            Err(Error::MissingCredential(_))
        ));
        assert!(http.requests.lock().unwrap().is_empty());
        config.headers.clear();
        let provider = config.provider(http).unwrap();
        assert!(matches!(
            provider.fetch(&query).await,
            Err(Error::Invalid("Expected text field"))
        ));
    }
}
