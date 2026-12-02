use std::{
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
    sync::mpsc,
};

use crate::engine::{EngineCommand, EngineStatus, SyncEngine};

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum IpcRequest {
    Status,
    Toggle,
    Enable,
    Disable,
    Push,
    ShowWindow,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct IpcResponse {
    pub ok: bool,
    pub status: Option<EngineStatus>,
    pub message: Option<String>,
}

pub async fn run_ipc_server(
    socket_path: &Path,
    engine: Arc<SyncEngine>,
    cmd_tx: mpsc::Sender<EngineCommand>,
    show_window: Arc<AtomicBool>,
) -> Result<()> {
    let _ = std::fs::remove_file(socket_path);
    if let Some(parent) = socket_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let listener = UnixListener::bind(socket_path)?;

    loop {
        let Ok((stream, _)) = listener.accept().await else {
            continue;
        };
        let engine = Arc::clone(&engine);
        let cmd_tx = cmd_tx.clone();
        let show_window = Arc::clone(&show_window);
        tokio::spawn(async move {
            let (reader, mut writer) = stream.into_split();
            let mut lines = BufReader::new(reader).lines();
            if let Ok(Some(line)) = lines.next_line().await {
                let resp = match serde_json::from_str::<IpcRequest>(&line) {
                    Ok(IpcRequest::Status) => IpcResponse {
                        ok: true,
                        status: Some(engine.status()),
                        message: None,
                    },
                    Ok(IpcRequest::Toggle) => {
                        let _ = cmd_tx.send(EngineCommand::Toggle).await;
                        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                        IpcResponse {
                            ok: true,
                            status: Some(engine.status()),
                            message: Some("toggled".into()),
                        }
                    }
                    Ok(IpcRequest::Enable) => {
                        let _ = cmd_tx.send(EngineCommand::SetEnabled(true)).await;
                        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                        IpcResponse {
                            ok: true,
                            status: Some(engine.status()),
                            message: Some("enabled".into()),
                        }
                    }
                    Ok(IpcRequest::Disable) => {
                        let _ = cmd_tx.send(EngineCommand::SetEnabled(false)).await;
                        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                        IpcResponse {
                            ok: true,
                            status: Some(engine.status()),
                            message: Some("disabled".into()),
                        }
                    }
                    Ok(IpcRequest::Push) => {
                        let _ = cmd_tx.send(EngineCommand::PushNow).await;
                        IpcResponse {
                            ok: true,
                            status: Some(engine.status()),
                            message: Some("push triggered".into()),
                        }
                    }
                    Ok(IpcRequest::ShowWindow) => {
                        show_window.store(true, Ordering::Relaxed);
                        IpcResponse {
                            ok: true,
                            status: Some(engine.status()),
                            message: Some("showing window".into()),
                        }
                    }
                    Err(e) => IpcResponse {
                        ok: false,
                        status: None,
                        message: Some(e.to_string()),
                    },
                };
                if let Ok(json) = serde_json::to_string(&resp) {
                    let _ = writer.write_all(format!("{json}\n").as_bytes()).await;
                }
            }
        });
    }
}

pub async fn send_ipc_command(socket_path: &Path, req: IpcRequest) -> Result<IpcResponse> {
    let mut stream = UnixStream::connect(socket_path).await?;
    let json = serde_json::to_string(&req)?;
    stream.write_all(format!("{json}\n").as_bytes()).await?;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    Ok(serde_json::from_str(&line)?)
}
