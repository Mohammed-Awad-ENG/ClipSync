use std::{net::SocketAddr, sync::Arc, time::Duration};

use clipsync_linux::{
    clipboard::{ClipboardBackend, ClipboardItem, MemoryClipboardBackend},
    config::{load_or_create_lan_tls, AppPaths, LinuxConfig},
    engine::{ConnectionState, EngineCommand, SyncEngine},
    image_proc::{png_to_webp, webp_to_png},
};
use clipsync_proto::MasterKey;
use clipsync_relay::{build_router, config::RelayConfig, state::RelayState};
use image::{ImageFormat, Rgba, RgbaImage};
use tempfile::TempDir;
use tokio::net::TcpListener;

#[test]
fn test_image_png_webp_roundtrip_and_resize() {
    let img = RgbaImage::from_pixel(2400, 1200, Rgba([10, 120, 220, 255]));
    let mut png_buf = std::io::Cursor::new(Vec::new());
    img.write_to(&mut png_buf, ImageFormat::Png).unwrap();

    let webp = png_to_webp(png_buf.get_ref(), 1920, 80.0).unwrap();
    let decoded_png = webp_to_png(&webp).unwrap();
    let decoded_img = image::load_from_memory(&decoded_png).unwrap();

    assert_eq!(decoded_img.width(), 1920);
    assert_eq!(decoded_img.height(), 960);
}

#[tokio::test]
async fn test_linux_engine_toggle_and_relay_sync() {
    // Spawn local relay
    let state = RelayState::new(RelayConfig::default());
    let app = build_router(state);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });

    let mk = MasterKey::generate();
    let dir_a = TempDir::new().unwrap();
    let dir_b = TempDir::new().unwrap();
    let paths_a = AppPaths::from_dir(dir_a.path());
    let paths_b = AppPaths::from_dir(dir_b.path());

    let cfg_a = LinuxConfig {
        relay_url: format!("ws://{addr}/ws"),
        lan_port: 0,
        device_name: "node-a".into(),
        ..Default::default()
    };

    let cfg_b = LinuxConfig {
        relay_url: format!("ws://{addr}/ws"),
        lan_port: 0,
        device_name: "node-b".into(),
        ..Default::default()
    };

    let tls_a = load_or_create_lan_tls(&paths_a, "node-a").unwrap();
    let tls_b = load_or_create_lan_tls(&paths_b, "node-b").unwrap();

    let clip_a = Arc::new(MemoryClipboardBackend::default());
    let clip_b = Arc::new(MemoryClipboardBackend::default());

    let (eng_a, rx_a, mut st_a) =
        SyncEngine::new(paths_a, cfg_a, mk.clone(), tls_a, clip_a.clone());
    let (eng_b, rx_b, _st_b) = SyncEngine::new(paths_b, cfg_b, mk, tls_b, clip_b.clone());

    let cmd_a = eng_a.command_sender();
    let cmd_b = eng_b.command_sender();

    let h_a = tokio::spawn(eng_a.run(rx_a));
    let h_b = tokio::spawn(eng_b.run(rx_b));

    // Wait until connected to relay
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if st_a.borrow().state == ConnectionState::ConnectedRelay {
                break;
            }
            st_a.changed().await.unwrap();
        }
    })
    .await
    .unwrap();

    // Write on A -> should appear on B
    clip_a
        .write_item(&ClipboardItem::Text("Hello from A!".into()))
        .unwrap();

    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if clip_b.read_current().unwrap() == Some(ClipboardItem::Text("Hello from A!".into())) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap();

    // Toggle A OFF -> state becomes Disabled
    cmd_a.send(EngineCommand::SetEnabled(false)).await.unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if st_a.borrow().state == ConnectionState::Disabled {
                break;
            }
            st_a.changed().await.unwrap();
        }
    })
    .await
    .unwrap();

    // Toggle A back ON -> reconnects to Relay
    cmd_a.send(EngineCommand::Toggle).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if st_a.borrow().state == ConnectionState::ConnectedRelay {
                break;
            }
            st_a.changed().await.unwrap();
        }
    })
    .await
    .unwrap();

    cmd_a.send(EngineCommand::Shutdown).await.unwrap();
    cmd_b.send(EngineCommand::Shutdown).await.unwrap();
    let _ = tokio::join!(h_a, h_b);
}
