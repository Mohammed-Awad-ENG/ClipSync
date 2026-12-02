use std::net::SocketAddr;

use axum_server::tls_rustls::RustlsConfig;
use clap::Parser;
use clipsync_relay::{
    build_router,
    config::{RelayConfig, TlsMode},
    state::RelayState,
};
use tracing::info;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    let config = RelayConfig::parse();
    let bind_addr = config.bind;
    let tls_mode = config.tls_mode;
    let tls_cert = config.tls_cert.clone();
    let tls_key = config.tls_key.clone();

    let state = RelayState::new(config);
    let app = build_router(state);

    match tls_mode {
        TlsMode::Proxy => {
            info!("clipsync-relay listening (proxy HTTP/WS) on {}", bind_addr);
            let listener = tokio::net::TcpListener::bind(bind_addr).await?;
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await?;
        }
        TlsMode::Direct => {
            let cert = tls_cert.ok_or("--tls-cert is required in direct TLS mode")?;
            let key = tls_key.ok_or("--tls-key is required in direct TLS mode")?;
            let rustls_cfg = RustlsConfig::from_pem_file(cert, key).await?;
            info!("clipsync-relay listening (direct WS-TLS) on {}", bind_addr);
            axum_server::bind_rustls(bind_addr, rustls_cfg)
                .serve(app.into_make_service_with_connect_info::<SocketAddr>())
                .await?;
        }
    }

    Ok(())
}
