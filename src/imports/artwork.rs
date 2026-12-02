use super::{
    Cancellation, ImportedCollection, ImportedTrack,
    model::Platform,
    urls::{self, ContentKind, ImportUrl},
};

pub async fn artwork_url(
    track: &ImportedTrack,
    cancel: &Cancellation,
) -> Result<Option<String>, String> {
    resolve(track, cancel, |target| async move {
        match target.provider {
            Platform::Spotify => super::public_spotify::fetch(&target, cancel).await,
            Platform::AppleMusic => super::public_apple::fetch(&target, cancel).await,
            Platform::Soundcloud => super::public_soundcloud::fetch(&target, cancel).await,
            _ => Err("Artwork metadata is unavailable for this provider.".into()),
        }
    })
    .await
}

async fn resolve<F, Fut>(
    track: &ImportedTrack,
    cancel: &Cancellation,
    fetch: F,
) -> Result<Option<String>, String>
where
    F: FnOnce(ImportUrl) -> Fut,
    Fut: std::future::Future<Output = Result<ImportedCollection, String>>,
{
    cancel.check()?;
    if let Some(url) = track
        .metadata
        .artwork_url
        .as_ref()
        .filter(|url| !url.trim().is_empty())
    {
        return Ok(Some(url.clone()));
    }
    let url = match (&track.origin.url, track.origin.platform) {
        (Some(url), _) => url.clone(),
        (None, Platform::Spotify) => format!(
            "https://open.spotify.com/track/{}",
            track.origin.external_id
        ),
        _ => return Ok(None),
    };
    let target = urls::detect(&url)?;
    if target.provider != track.origin.platform || target.kind != ContentKind::Track {
        return Err("Artwork metadata requires the original song link.".into());
    }
    let collection = fetch(target).await?;
    cancel.check()?;
    Ok(collection
        .tracks
        .into_iter()
        .find(|item| {
            item.origin.platform == track.origin.platform
                && item.origin.external_id == track.origin.external_id
        })
        .and_then(|item| item.metadata.artwork_url)
        .filter(|url| !url.trim().is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn saved_summary_without_artwork_resolves_the_original_track_and_ignores_other_tracks() {
        let summary = super::super::model::fixture("abc123", "Original song");
        for id in ["abc123", "different"] {
            let mut detail = summary.clone();
            detail.origin.external_id = id.into();
            detail.metadata.artwork_url = Some("https://i.scdn.co/image/cover".into());
            let result = resolve(&summary, &Cancellation::default(), |target| async move {
                assert_eq!(target.kind, ContentKind::Track);
                assert_eq!(target.id, "abc123");
                Ok(ImportedCollection {
                    source_url: target.url,
                    provider: target.provider,
                    kind: target.kind,
                    title: "Song".into(),
                    artwork_url: None,
                    tracks: vec![detail],
                    warnings: vec![],
                })
            })
            .await
            .unwrap();
            assert_eq!(
                result.as_deref(),
                (id == "abc123").then_some("https://i.scdn.co/image/cover")
            );
        }
    }

    #[tokio::test]
    async fn existing_artwork_does_not_fetch_track_metadata() {
        let mut track = super::super::model::fixture("abc123", "Song");
        track.metadata.artwork_url = Some("https://i.scdn.co/image/cover".into());
        let cover = resolve(&track, &Cancellation::default(), |_| async {
            panic!("unexpected metadata request")
        })
        .await
        .unwrap();
        assert_eq!(cover, track.metadata.artwork_url);
    }
}
