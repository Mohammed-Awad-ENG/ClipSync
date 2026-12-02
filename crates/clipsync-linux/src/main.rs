use std::sync::{atomic::AtomicBool, Arc};

use anyhow::Result;
use clap::{Parser, Subcommand};
use clipsync_linux::{
    clipboard::create_default_backend,
    config::{
        load_or_create_lan_tls, load_or_create_master_key, save_master_key, AppPaths, LinuxConfig,
    },
    engine::{EngineCommand, SyncEngine},
    gui::launch_gtk_gui,
    ipc::{run_ipc_server, send_ipc_command, IpcRequest},
    tray::spawn_tray,
};
use clipsync_proto::{
    compute_sas, derive_pairing_key, encrypt_aead, random_nonce, PairControl, PairingUri,
};
use futures_util::{SinkExt, StreamExt};
use qrcode::{render::unicode, QrCode};
use tokio_tungstenite::{connect_async, tungstenite::Message};
use tracing::info;
use tracing_subscriber::EnvFilter;
use x25519_dalek::{EphemeralSecret, PublicKey};

#[derive(Parser)]
#[command(name = "clipsync", about = "ClipSync Linux desktop app and daemon")]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Launch the ClipSync Desktop GUI + background sync engine + system tray (default)
    Gui {
        #[arg(long)]
        relay: Option<String>,
        #[arg(long)]
        minimized: bool,
        #[arg(long)]
        tab: Option<String>,
    },
    /// Run headless background daemon + system tray only
    Daemon {
        #[arg(long)]
        relay: Option<String>,
    },
    /// Toggle Always-On connectivity on the running app
    Toggle,
    /// Enable Always-On connectivity
    Enable,
    /// Pause/disconnect Always-On connectivity
    Disable,
    /// Push current clipboard immediately
    Push,
    /// Query status
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Display pairing QR code and optionally open a 6-character relay pairing session
    Pair {
        #[arg(long)]
        remote: bool,
        #[arg(long)]
        show_uri: bool,
    },
    /// Import a clipsync://pair?... URI to join an existing sync group
    ImportUri { uri: String },
}

fn main() -> Result<()> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    let cli = Cli::parse();
    let paths = AppPaths::discover()?;

    match cli.command.unwrap_or(Commands::Gui {
        relay: None,
        minimized: false,
        tab: None,
    }) {
        Commands::Gui {
            relay,
            minimized,
            tab,
        } => run_gui(paths, relay, minimized, tab),
        Commands::Daemon { relay } => {
            let rt = tokio::runtime::Runtime::new()?;
            rt.block_on(run_headless(paths, relay))
        }
        Commands::Toggle => {
            let rt = tokio::runtime::Runtime::new()?;
            let resp = rt.block_on(send_ipc_command(&paths.socket_file, IpcRequest::Toggle))?;
            println!("{}", serde_json::to_string_pretty(&resp)?);
            Ok(())
        }
        Commands::Enable => {
            let rt = tokio::runtime::Runtime::new()?;
            let resp = rt.block_on(send_ipc_command(&paths.socket_file, IpcRequest::Enable))?;
            println!("{}", serde_json::to_string_pretty(&resp)?);
            Ok(())
        }
        Commands::Disable => {
            let rt = tokio::runtime::Runtime::new()?;
            let resp = rt.block_on(send_ipc_command(&paths.socket_file, IpcRequest::Disable))?;
            println!("{}", serde_json::to_string_pretty(&resp)?);
            Ok(())
        }
        Commands::Push => {
            let rt = tokio::runtime::Runtime::new()?;
            let resp = rt.block_on(send_ipc_command(&paths.socket_file, IpcRequest::Push))?;
            println!("{}", serde_json::to_string_pretty(&resp)?);
            Ok(())
        }
        Commands::Status { json } => {
            let rt = tokio::runtime::Runtime::new()?;
            let resp = rt.block_on(send_ipc_command(&paths.socket_file, IpcRequest::Status))?;
            if json {
                println!("{}", serde_json::to_string(&resp)?);
            } else if let Some(st) = resp.status {
                println!(
                    "Enabled: {} | State: {:?} | LAN Peers: {} | Relay: {}",
                    st.sync_enabled, st.state, st.lan_peers, st.relay_url
                );
            }
            Ok(())
        }
        Commands::Pair { remote, show_uri } => {
            let cfg = LinuxConfig::load_or_create(&paths)?;
            let mk = load_or_create_master_key(&paths)?;
            let lan_tls = load_or_create_lan_tls(&paths, &cfg.device_name)?;
            let uri = PairingUri {
                master_key: mk.clone(),
                relay_url: cfg.relay_url.clone(),
                device_name: cfg.device_name.clone(),
                lan_addr: detect_local_lan_addr(cfg.lan_port),
                cert_fp: Some(lan_tls.cert_sha256.clone()),
            }
            .to_uri();

            let qr = QrCode::new(uri.as_bytes())?;
            let rendered = qr
                .render::<unicode::Dense1x2>()
                .dark_color(unicode::Dense1x2::Light)
                .light_color(unicode::Dense1x2::Dark)
                .build();
            print!("{}", format_pair_output(&rendered, &uri, show_uri));

            if remote {
                let rt = tokio::runtime::Runtime::new()?;
                rt.block_on(run_remote_pair(&cfg, &mk))?;
            }
            Ok(())
        }
        Commands::ImportUri { uri } => {
            let parsed = PairingUri::from_uri(&uri)?;
            let mut cfg = LinuxConfig::load_or_create(&paths)?;
            cfg.relay_url = parsed.relay_url;
            cfg.save(&paths)?;
            save_master_key(&paths, &parsed.master_key)?;
            println!(
                "Imported pairing key for relay {}. Restart ClipSync to apply.",
                cfg.relay_url
            );
            Ok(())
        }
    }
}

struct EngineSetup {
    engine: Arc<SyncEngine>,
    cmd_rx: tokio::sync::mpsc::Receiver<EngineCommand>,
    status_rx: tokio::sync::watch::Receiver<clipsync_linux::engine::EngineStatus>,
    pairing_uri: String,
    master_key: clipsync_proto::MasterKey,
}

fn setup_engine(paths: AppPaths, relay: Option<String>) -> Result<EngineSetup> {
    let mut cfg = LinuxConfig::load_or_create(&paths)?;
    if let Some(url) = relay {
        cfg.relay_url = url;
        cfg.save(&paths)?;
    }
    let mk = load_or_create_master_key(&paths)?;
    let lan_tls = load_or_create_lan_tls(&paths, &cfg.device_name)?;
    let pairing_uri = PairingUri {
        master_key: mk.clone(),
        relay_url: cfg.relay_url.clone(),
        device_name: cfg.device_name.clone(),
        lan_addr: detect_local_lan_addr(cfg.lan_port),
        cert_fp: Some(lan_tls.cert_sha256.clone()),
    }
    .to_uri();

    let backend: Arc<dyn clipsync_linux::clipboard::ClipboardBackend> =
        Arc::from(create_default_backend());
    let backend_name = backend.name();
    info!("using clipboard backend: {}", backend_name);

    let (engine, cmd_rx, status_rx) = SyncEngine::new(paths, cfg, mk.clone(), lan_tls, backend);
    Ok(EngineSetup {
        engine,
        cmd_rx,
        status_rx,
        pairing_uri,
        master_key: mk,
    })
}

fn detect_local_lan_addr(port: u16) -> Option<String> {
    let sock = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("192.0.2.1:80").ok()?;
    let ip = sock.local_addr().ok()?.ip();
    if ip.is_loopback() {
        return None;
    }
    Some(format!("{ip}:{port}"))
}

fn run_gui(
    paths: AppPaths,
    relay: Option<String>,
    start_minimized: bool,
    initial_tab: Option<String>,
) -> Result<()> {
    let rt = tokio::runtime::Runtime::new()?;
    let rt_handle = rt.handle().clone();

    // If another instance is already running, bring its window to front and exit
    if !start_minimized
        && rt
            .block_on(send_ipc_command(&paths.socket_file, IpcRequest::ShowWindow))
            .is_ok()
    {
        return Ok(());
    }

    let EngineSetup {
        engine,
        cmd_rx,
        status_rx,
        pairing_uri,
        master_key: mk,
    } = setup_engine(paths, relay)?;
    let cmd_tx = engine.command_sender();
    let show_window = Arc::new(AtomicBool::new(false));
    let quit_requested = Arc::new(AtomicBool::new(false));

    let sock_path = AppPaths::discover()?.socket_file;
    let ipc_engine = Arc::clone(&engine);
    let ipc_cmd_tx = cmd_tx.clone();
    let ipc_show = Arc::clone(&show_window);
    rt.spawn(async move {
        if let Err(e) = run_ipc_server(&sock_path, ipc_engine, ipc_cmd_tx, ipc_show).await {
            tracing::warn!("IPC server error: {}", e);
        }
    });

    let tray_status_rx = status_rx.clone();
    let tray_cmd_tx = cmd_tx.clone();
    let tray_uri = pairing_uri.clone();
    let tray_show = Arc::clone(&show_window);
    let tray_quit = Arc::clone(&quit_requested);
    rt.spawn(async move {
        spawn_tray(tray_status_rx, tray_cmd_tx, tray_show, tray_quit, tray_uri).await;
    });

    let run_engine = Arc::clone(&engine);
    rt.spawn(async move {
        if let Err(e) = run_engine.run(cmd_rx).await {
            tracing::error!("sync engine error: {}", e);
        }
    });

    let gui_paths = AppPaths::discover()?;
    launch_gtk_gui(
        engine,
        cmd_tx,
        status_rx,
        rt_handle,
        pairing_uri,
        mk,
        gui_paths,
        show_window,
        quit_requested,
        start_minimized,
        initial_tab,
    )
}

async fn run_headless(paths: AppPaths, relay: Option<String>) -> Result<()> {
    let EngineSetup {
        engine,
        cmd_rx,
        status_rx,
        pairing_uri,
        ..
    } = setup_engine(paths, relay)?;
    let cmd_tx = engine.command_sender();
    let show_window = Arc::new(AtomicBool::new(false));
    let quit_requested = Arc::new(AtomicBool::new(false));

    let sock_path = AppPaths::discover()?.socket_file;
    let ipc_engine = Arc::clone(&engine);
    let ipc_cmd_tx = cmd_tx.clone();
    let ipc_show = Arc::clone(&show_window);
    tokio::spawn(async move {
        if let Err(e) = run_ipc_server(&sock_path, ipc_engine, ipc_cmd_tx, ipc_show).await {
            tracing::warn!("IPC server error: {}", e);
        }
    });

    let tray_cmd_tx = cmd_tx.clone();
    tokio::spawn(async move {
        spawn_tray(
            status_rx,
            tray_cmd_tx,
            show_window,
            quit_requested,
            pairing_uri,
        )
        .await;
    });

    let sig_cmd_tx = cmd_tx.clone();
    tokio::spawn(async move {
        let _ = tokio::signal::ctrl_c().await;
        let _ = sig_cmd_tx.send(EngineCommand::Shutdown).await;
    });

    engine.run(cmd_rx).await
}

async fn run_remote_pair(cfg: &LinuxConfig, mk: &clipsync_proto::MasterKey) -> Result<()> {
    let pair_url = cfg.relay_url.trim_end_matches("/ws").to_string() + "/pair";
    let (mut ws, _) = connect_async(&pair_url).await?;
    let sec = EphemeralSecret::random_from_rng(rand::thread_rng());
    let pk = PublicKey::from(&sec);
    let pk_commit = clipsync_proto::sha256_hex(pk.as_bytes());

    ws.send(Message::Text(
        serde_json::to_string(&PairControl::CreateSession {
            pk_commit,
            device_name: cfg.device_name.clone(),
        })?
        .into(),
    ))
    .await?;

    let created_txt = ws
        .next()
        .await
        .ok_or_else(|| anyhow::anyhow!("closed"))??
        .into_text()?;
    let PairControl::SessionCreated {
        code,
        expires_in_secs,
    } = serde_json::from_str(&created_txt)?
    else {
        anyhow::bail!("unexpected response: {created_txt}");
    };
    println!("Pairing session code (valid {expires_in_secs}s): {code}");

    let joined_txt = ws
        .next()
        .await
        .ok_or_else(|| anyhow::anyhow!("closed"))??
        .into_text()?;
    let PairControl::PeerJoined {
        pk_commit: peer_commit,
        device_name,
    } = serde_json::from_str(&joined_txt)?
    else {
        anyhow::bail!("unexpected response: {joined_txt}");
    };

    ws.send(Message::Text(
        serde_json::to_string(&PairControl::RevealPk {
            pk: hex::encode(pk.as_bytes()),
        })?
        .into(),
    ))
    .await?;

    let reveal_txt = ws
        .next()
        .await
        .ok_or_else(|| anyhow::anyhow!("closed"))??
        .into_text()?;
    let PairControl::RevealPk { pk: peer_pk_hex } = serde_json::from_str(&reveal_txt)? else {
        anyhow::bail!("expected reveal_pk, got: {reveal_txt}");
    };
    let peer_pk_bytes: [u8; 32] = hex::decode(peer_pk_hex)?
        .try_into()
        .map_err(|_| anyhow::anyhow!("bad peer pk"))?;
    if clipsync_proto::sha256_hex(&peer_pk_bytes) != peer_commit {
        anyhow::bail!("peer public key commitment mismatch");
    }
    let shared = sec
        .diffie_hellman(&PublicKey::from(peer_pk_bytes))
        .to_bytes();
    let sas = compute_sas(&shared, pk.as_bytes(), &peer_pk_bytes);

    println!("Peer '{device_name}' joined! Verify SAS code matches Android: {sas}");
    println!("Press ENTER to confirm and transfer key (or Ctrl+C to abort)...");
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;

    let pair_key = derive_pairing_key(&shared, pk.as_bytes(), &peer_pk_bytes);
    let nonce = random_nonce();
    let ct = encrypt_aead(&pair_key, b"clipsync/v1/key-transfer", &nonce, &mk.0)?;
    ws.send(Message::Text(
        serde_json::to_string(&PairControl::KeyTransfer {
            nonce: hex::encode(nonce),
            ciphertext: hex::encode(ct),
        })?
        .into(),
    ))
    .await?;
    println!("Key transferred successfully!");
    Ok(())
}

fn format_pair_output(rendered_qr: &str, uri: &str, show_uri: bool) -> String {
    if show_uri {
        format!(
            "This QR code contains your secret key. Do not share it or take a screenshot of it.\nScan this QR code in ClipSync Android:\n{rendered_qr}\n\nURI: {uri}\n\n"
        )
    } else {
        format!("{rendered_qr}\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_pair_output() {
        let qr_only = format_pair_output("[QR]", "clipsync://secret", false);
        assert_eq!(qr_only, "[QR]\n");
        assert!(!qr_only.contains("clipsync://secret"));

        let with_uri = format_pair_output("[QR]", "clipsync://secret", true);
        assert!(with_uri.starts_with(
            "This QR code contains your secret key. Do not share it or take a screenshot of it.\n"
        ));
        assert!(with_uri.contains("URI: clipsync://secret"));
    }
}
