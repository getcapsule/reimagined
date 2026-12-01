use capsule_lyrics::{Lyrics, Mode, PlaybackId, ProviderId, Service, State, Track, TrackKey};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.len() < 3 {
        return Err(
            "Usage: lookup TITLE ARTIST DURATION_SECONDS [lrclib|netease|kugou|all]".into(),
        );
    }
    let duration = args[2]
        .parse::<u64>()?
        .checked_mul(1000)
        .ok_or("Duration overflow")?;
    let data = tempfile::tempdir()?;
    let mut service = Service::with_builtins(data.path().to_owned()).await?;
    let ids = match args.get(3).map(String::as_str).unwrap_or("all") {
        "all" => vec!["lrclib", "netease", "kugou"],
        id => vec![id],
    };
    for (index, id) in ids.into_iter().enumerate() {
        let query = Track {
            key: TrackKey::new("live-smoke-check"),
            title: args[0].clone(),
            artist: args[1].clone(),
            album: None,
            duration_ms: Some(duration),
        };
        let mut receiver = service.start(
            PlaybackId(index as u64),
            query,
            Mode::Source(ProviderId::new(id)?),
            true,
        );
        loop {
            receiver.changed().await?;
            let update = receiver.borrow().clone();
            match update.state {
                State::Loading
                | State::Ready {
                    searching_synced: true,
                    ..
                } => {}
                State::Ready { result, .. } => {
                    let (kind, count) = match &result.document.lyrics {
                        Lyrics::Synced(lyrics) => ("synced lines", lyrics.lines().len()),
                        Lyrics::Plain(lyrics) => ("plain characters", lyrics.chars().count()),
                        Lyrics::Instrumental => ("instrumental", 0),
                    };
                    println!(
                        "{id}: {} by {}, {count} {kind}",
                        result.document.title, result.document.artist
                    );
                    break;
                }
                other => {
                    println!("{id}: {other:?}");
                    break;
                }
            }
        }
    }
    Ok(())
}
