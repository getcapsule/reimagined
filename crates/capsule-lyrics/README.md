# Capsule lyrics engine

Renderer-independent lyrics support, exported by the application as `capsule::lyrics`.

The current Iced app connects this engine through `src/player_ui/lyrics.rs` and its asynchronous controller in `src/player_ui/lyrics/engine.rs`. The panel loads on demand, persists source selection, animates exact word timestamps or highlights active lines using playback position, and cancels when hidden. These UI adapters can be replaced by GPUI without changing this crate.

Built-ins ship in this order: **LRCLIB, NetEase Cloud Music, KuGou**. They make direct HTTPS requests with no external runtime or Capsule server. NetEase and KuGou use unofficial endpoints and can change. Live availability must be checked in the deployment environment; fixture tests are not a live-service guarantee.

## GPUI integration

Create one service off the UI/audio thread using `Service::with_builtins(data_directory).await`. Keep it alive across songs. The constructor enables the three built-ins by default and restores saved source preferences when available.

For each playback instance, call `start(PlaybackId, Track, Mode, refresh)` and subscribe to the returned Tokio watch receiver. `Mode::Automatic` walks enabled sources in preference order; `Mode::Source(id)` never falls back. A new start cancels the previous lookup. Calling start again with the same playback ID, metadata, and mode reuses that session unless refresh is requested. Issue a new `PlaybackId` when the song changes or restarts, and ignore updates whose ID no longer matches. When changing source or refreshing within the same playback, replace the subscription and discard queued events from the previous receiver; a playback ID alone does not distinguish these sessions.

States distinguish loading, ready lyrics, instrumental, missing metadata, unavailable source, no match, and errors. A ready plain or line-timed result can carry `searching_synced: true` while Automatic mode looks for richer timing. Word-timed results are preferred; a specifically selected source never falls back. Watch receivers retain the newest state; a fast lookup can coalesce intermediate updates. Read the current state after each notification and once more if the channel closes. A terminal result remains readable after the worker ends.

`Track` requires a stable application key, title, and artist; album and duration are optional. Do not put a filesystem path in the title or track key. Duration is in milliseconds. Synced activation requires matching metadata and durations within two seconds. Unknown/differing duration degrades otherwise matching timed text to plain lyrics. `Candidate::match_recording` exposes rejection reasons; APIs may fetch lyrics only for their closest metadata match.

For `Lyrics::Synced`, use `active_lines(playback_position_ms, user_offset_ms)` to obtain the active group, including simultaneous lines and blank instrumental gaps. The clock comes from playback, not an independent lyrics timer. Positive user offsets advance highlighting; the LRC offset is already accounted for. The last group stays active after its timestamp. GPUI owns layout, scrolling, animation, and any seek action. Enhanced LRC `<mm:ss.xxx>` tags are preserved as `Line.words`, including provider-defined spacing and syllable segments. NetEase YRC is normalized into the same structure. Use `adjusted_position` when comparing playback against word timestamps; it includes document and user offsets. The Iced adapter fades each word in over 120 ms from its exact start. It never estimates word starts or splits line timestamps into guessed word timing.

Use `sources()` for labels/enabled state. Clone `preferences()`, change source order/enabled flags or the saved default mode, and persist with `configure(...).await`. Pass the chosen mode into `start`; it is explicit so preview lookups cannot silently change the saved mode. Disabling/removing an explicitly chosen source reports unavailable. Timing offsets are stored separately with `set_offset` and `offset`.

## Custom JSON sources

The frontend chooses a configuration directory such as `<config>/Capsule/lyrics/sources`. Put JSON files there and call `reload_configs(directory, Arc<dyn Transport>).await` explicitly. `Http::new()` supplies the production transport. Alternatively construct the built-ins and configurations with a shared transport before `Service::new`. Imported sources start disabled until enabled through preferences. Existing settings are preserved by stable provider ID. Invalid reloads do not discard the working source set.

See [custom-source.json](examples/custom-source.json). It is an example schema using a deliberately nonexistent host, not a working provider. Replace the endpoint and response pointers with those of the API being configured.

- Version is `1`; source IDs use lowercase letters, digits, and hyphens. Built-in IDs are reserved.
- One GET to a fixed HTTPS endpoint, with query templates `{title}`, `{artist}`, `{album}`, `{duration}`. Duration is seconds; optional parameters are omitted when absent. Template substitution does not interpret inserted metadata as another template.
- `records` is a JSON Pointer to an object or array; empty string means the root. Candidate fields are JSON Pointers relative to each object. Title and artist are required; optional missing fields are accepted, but fields with incorrect types fail. Declare returned duration units as `seconds` or `milliseconds`.
- `plain` maps to text and `synced` maps to LRC text, including enhanced word timestamps. Map `instrumental` only if the API supplies a meaningful boolean. No local lyrics-file scanning, scripts, scraping, or multi-step authentication.
- Headers can be fixed strings or environment references such as `{ "env": "MY_KEY", "prefix": "Bearer " }`. Keep credentials out of shared configuration files. Missing variables produce a credential error before a request is sent.
- Configuration edits change the provider cache fingerprint. Redirects cannot cross origins. Errors omit URLs, tokens, headers, and response bodies.

## Cache and limits

`Cache::open(data_directory)` uses a dedicated `lyrics.sqlite3`. The service runs database calls at a blocking-task boundary. Result keys include normalized metadata, duration, provider, configuration fingerprint, and schema version. Positive results expire after seven days and misses after 15 minutes. Transient failures are not negative-cached. Stale positive data can remain available when its provider fails, marked `Freshness::Stale`.

Result payloads are limited to 2,000 entries and 32 MiB with LRU eviction; SQLite page/WAL overhead is additional. `clear_cache()` preserves source settings and offsets. Explicit refresh bypasses cached result freshness but respects rate-limit cooldowns. Requests have eight-second timeouts, a one-MiB body limit, and at most 20 candidates. A lookup has a 30-second deadline. No bulk scanning or lyrics-file probing occurs.

## Checks

```sh
cargo test --locked --manifest-path crates/capsule-lyrics/Cargo.toml --target-dir target/lyrics-check
cargo clippy --locked --manifest-path crates/capsule-lyrics/Cargo.toml --target-dir target/lyrics-check --all-targets -- -D warnings
```

Loopback transport tests need TCP permission. They are opt-in locally and enabled in CI:

```sh
cargo test --locked --manifest-path crates/capsule-lyrics/Cargo.toml --target-dir target/lyrics-check -- --include-ignored
```

Opt-in live check, printing status and counts rather than lyric content:

```sh
cargo run --locked --manifest-path crates/capsule-lyrics/Cargo.toml --target-dir target/lyrics-check --example lookup -- "Yellow" "Coldplay" 266 all
```

Live services are never called by ordinary tests.
