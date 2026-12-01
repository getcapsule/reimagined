mod kugou;
mod lrclib;
mod netease;
mod yrc;

use crate::{Candidate, Error, Provider, Track, Transport};
use std::sync::Arc;

pub fn builtins(transport: Arc<dyn Transport>) -> Result<Vec<Arc<dyn Provider>>, Error> {
    Ok(vec![
        Arc::new(lrclib::Lrclib::new(Arc::clone(&transport))?),
        Arc::new(netease::Netease::new(Arc::clone(&transport))?),
        Arc::new(kugou::Kugou::new(transport)?),
    ])
}

fn best<T>(values: impl Iterator<Item = (Candidate, T)>, track: &Track) -> Option<(Candidate, T)> {
    values
        .filter(|(c, _)| c.match_recording(track).is_ok())
        .min_by_key(|(c, _)| {
            c.duration_ms
                .zip(track.duration_ms)
                .map_or(u64::MAX, |(a, b)| a.abs_diff(b))
        })
}

fn text(value: &serde_json::Value, key: &str) -> Option<String> {
    value
        .get(key)?
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

pub(crate) fn milliseconds(value: Option<f64>, scale: f64) -> Option<u64> {
    value
        .map(|n| n * scale)
        .filter(|n| n.is_finite() && *n > 0. && *n < u64::MAX as f64)
        .map(|n| n.round() as u64)
}
