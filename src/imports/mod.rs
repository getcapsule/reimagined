mod artwork;
mod http;
pub mod model;
mod public_apple;
mod public_http;
mod public_soundcloud;
mod public_spotify;
pub mod urls;

pub use artwork::artwork_url;
pub use http::Cancellation;
pub use model::{ImportedCollection, ImportedTrack};

pub async fn fetch(url: &str, cancel: &Cancellation) -> Result<ImportedCollection, String> {
    use model::Platform;
    let target = urls::detect(url)?;
    if target.kind != urls::ContentKind::Playlist {
        return Err("Paste a public Apple Music, Spotify, or SoundCloud playlist link.".into());
    }
    match target.provider {
        Platform::AppleMusic => public_apple::fetch(&target, cancel).await,
        Platform::Spotify => public_spotify::fetch(&target, cancel).await,
        Platform::Soundcloud => public_soundcloud::fetch(&target, cancel).await,
        _ => Err("Playlist imports currently support Apple Music, Spotify, and SoundCloud.".into()),
    }
}
