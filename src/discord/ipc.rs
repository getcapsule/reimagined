use discord_rich_presence::activity::Activity;
use serde_json::{Value, json};
use std::{io, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[cfg(unix)]
use tokio::net::UnixStream as Pipe;
#[cfg(windows)]
use tokio::net::windows::named_pipe::NamedPipeClient as Pipe;

const TIMEOUT: Duration = Duration::from_millis(500);
const MAX_FRAME: usize = 64 * 1024;

pub(super) struct Client {
    id: String,
    connection: Option<(Pipe, tokio::runtime::Runtime)>,
    nonce: u64,
}

impl Client {
    pub(super) fn new(id: &str) -> Self {
        Self {
            id: id.into(),
            connection: None,
            nonce: 0,
        }
    }

    pub(super) fn connect(&mut self) -> io::Result<()> {
        let id = self.id.clone();
        self.connect_with(async {
            let mut pipe = open().await?;
            send(&mut pipe, 0, &json!({"v": 1, "client_id": id})).await?;
            receive(&mut pipe, |frame| frame["evt"] == "READY").await?;
            Ok(pipe)
        })
    }

    fn connect_with(&mut self, connect: impl Future<Output = io::Result<Pipe>>) -> io::Result<()> {
        self.close();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let pipe = runtime.block_on(bounded(connect))?;
        self.connection = Some((pipe, runtime));
        Ok(())
    }

    pub(super) fn update(&mut self, activity: Option<Activity<'static>>) -> io::Result<()> {
        let (pipe, runtime) = self
            .connection
            .as_mut()
            .ok_or(io::ErrorKind::NotConnected)?;
        self.nonce = self.nonce.wrapping_add(1);
        let nonce = self.nonce.to_string();
        runtime.block_on(bounded(async {
            send(
                pipe,
                1,
                &json!({
                    "cmd": "SET_ACTIVITY",
                    "args": {"pid": std::process::id(), "activity": activity},
                    "nonce": nonce,
                }),
            )
            .await?;
            receive(pipe, |frame| frame["nonce"] == nonce.as_str()).await
        }))
    }

    pub(super) fn close(&mut self) {
        if let Some((pipe, runtime)) = self.connection.take() {
            drop(pipe);
            runtime.shutdown_timeout(TIMEOUT);
        }
    }
}

async fn bounded<T>(operation: impl Future<Output = io::Result<T>>) -> io::Result<T> {
    tokio::time::timeout(TIMEOUT, operation)
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "Discord IPC timed out"))?
}

async fn send(pipe: &mut Pipe, opcode: u32, value: &Value) -> io::Result<()> {
    let payload = serde_json::to_vec(value)?;
    send_frame(pipe, opcode, &payload).await
}

async fn send_frame(pipe: &mut Pipe, opcode: u32, payload: &[u8]) -> io::Result<()> {
    let len = u32::try_from(payload.len()).map_err(|_| io::ErrorKind::InvalidData)?;
    pipe.write_all(&opcode.to_le_bytes()).await?;
    pipe.write_all(&len.to_le_bytes()).await?;
    pipe.write_all(payload).await
}

async fn receive(pipe: &mut Pipe, accepted: impl Fn(&Value) -> bool) -> io::Result<()> {
    loop {
        let opcode = pipe.read_u32_le().await?;
        let len = pipe.read_u32_le().await? as usize;
        if len > MAX_FRAME {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut payload = vec![0; len];
        pipe.read_exact(&mut payload).await?;
        match opcode {
            1 => {
                let frame: Value = serde_json::from_slice(&payload)?;
                if frame["evt"] == "ERROR" {
                    return Err(io::Error::other("Discord rejected the IPC request"));
                }
                if accepted(&frame) {
                    return Ok(());
                }
            }
            2 => return Err(io::ErrorKind::ConnectionAborted.into()),
            3 => send_frame(pipe, 4, &payload).await?,
            _ => {}
        }
    }
}

#[cfg(windows)]
async fn open() -> io::Result<Pipe> {
    use tokio::net::windows::named_pipe::ClientOptions;
    for index in 0..10 {
        if let Ok(pipe) = ClientOptions::new().open(format!(r"\\.\pipe\discord-ipc-{index}")) {
            return Ok(pipe);
        }
    }
    Err(io::ErrorKind::NotFound.into())
}

#[cfg(unix)]
async fn open() -> io::Result<Pipe> {
    for key in ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"] {
        let Some(base) = std::env::var_os(key).map(std::path::PathBuf::from) else {
            continue;
        };
        if let Ok(pipe) = open_in(&base).await {
            return Ok(pipe);
        }
        if key == "XDG_RUNTIME_DIR"
            && std::env::var_os("SNAP").is_some()
            && let Some(parent) = base.parent()
            && let Ok(pipe) = open_in(parent).await
        {
            return Ok(pipe);
        }
    }
    open_in(std::path::Path::new("/tmp")).await
}

#[cfg(unix)]
async fn open_in(base: &std::path::Path) -> io::Result<Pipe> {
    for folder in [
        "",
        "app/com.discordapp.Discord",
        "app/dev.vencord.Vesktop",
        ".flatpak/com.discordapp.Discord/xdg-run",
        ".flatpak/dev.vencord.Vesktop/xdg-run",
        "snap.discord-canary",
        "snap.discord",
    ] {
        for index in 0..10 {
            if let Ok(pipe) =
                Pipe::connect(base.join(folder).join(format!("discord-ipc-{index}"))).await
            {
                return Ok(pipe);
            }
        }
    }
    Err(io::ErrorKind::NotFound.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deadline_covers_a_peer_that_never_acknowledges() -> io::Result<()> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        runtime.block_on(async {
            let start = std::time::Instant::now();
            let Err(error) = bounded(std::future::pending::<io::Result<()>>()).await else {
                return Err(io::Error::other("stalled IPC completed successfully"));
            };
            assert_eq!(error.kind(), io::ErrorKind::TimedOut);
            assert!(start.elapsed() < Duration::from_secs(3));
            Ok(())
        })
    }
    #[cfg(windows)]
    #[test]
    fn windows_pipe_acknowledges_activity_clear_before_close() -> anyhow::Result<()> {
        use tokio::net::windows::named_pipe::{ClientOptions, ServerOptions};

        let path = format!(
            r"\\.\pipe\capsule-ipc-test-{}-{}",
            std::process::id(),
            fastrand::u64(..)
        );
        let server_path = path.clone();
        let (ready, listening) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || -> anyhow::Result<()> {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            runtime.block_on(async {
                let mut pipe = ServerOptions::new()
                    .first_pipe_instance(true)
                    .create(server_path)?;
                ready.send(())?;
                tokio::time::timeout(Duration::from_secs(3), async {
                    pipe.connect().await?;
                    for opening in [true, false] {
                        anyhow::ensure!(pipe.read_u32_le().await? == 1);
                        let len = pipe.read_u32_le().await? as usize;
                        anyhow::ensure!(len <= MAX_FRAME);
                        let mut bytes = vec![0; len];
                        pipe.read_exact(&mut bytes).await?;
                        let frame: Value = serde_json::from_slice(&bytes)?;
                        anyhow::ensure!(frame["cmd"] == "SET_ACTIVITY");
                        anyhow::ensure!(frame["args"]["activity"].is_object() == opening);
                        let ack =
                            serde_json::to_vec(&json!({"nonce": frame["nonce"], "evt": null}))?;
                        pipe.write_u32_le(1).await?;
                        pipe.write_u32_le(u32::try_from(ack.len())?).await?;
                        pipe.write_all(&ack).await?;
                    }
                    anyhow::ensure!(pipe.read_u32_le().await.is_err());
                    Ok::<_, anyhow::Error>(())
                })
                .await?
            })
        });
        listening.recv_timeout(Duration::from_secs(2))?;
        let mut client = Client::new("1577367506853564599");
        client.connect_with(async { ClientOptions::new().open(path) })?;
        client.update(Some(Activity::new().details("test track")))?;
        client.update(None)?;
        client.close();
        server
            .join()
            .map_err(|_| anyhow::anyhow!("test IPC peer panicked"))??;
        Ok(())
    }
}
