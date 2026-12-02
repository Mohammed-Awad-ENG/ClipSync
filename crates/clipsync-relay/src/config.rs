use std::net::SocketAddr;
use std::path::PathBuf;

use clap::{Parser, ValueEnum};

#[derive(Debug, Clone, Copy, ValueEnum, PartialEq, Eq)]
pub enum TlsMode {
    Proxy,
    Direct,
}

#[derive(Debug, Clone, Parser)]
#[command(
    name = "clipsync-relay",
    about = "Zero-knowledge WebSocket relay for ClipSync"
)]
pub struct RelayConfig {
    #[arg(long, env = "CLIPSYNC_RELAY_BIND", default_value = "0.0.0.0:8443")]
    pub bind: SocketAddr,

    #[arg(long, env = "CLIPSYNC_TLS_MODE", value_enum, default_value_t = TlsMode::Proxy)]
    pub tls_mode: TlsMode,

    #[arg(long, env = "CLIPSYNC_TLS_CERT")]
    pub tls_cert: Option<PathBuf>,

    #[arg(long, env = "CLIPSYNC_TLS_KEY")]
    pub tls_key: Option<PathBuf>,

    #[arg(long, env = "CLIPSYNC_BUFFER_MAX_MSGS", default_value_t = 5)]
    pub buffer_max_msgs: usize,

    #[arg(long, env = "CLIPSYNC_BUFFER_MAX_BYTES", default_value_t = 8 * 1024 * 1024)]
    pub buffer_max_bytes: usize,

    #[arg(long, env = "CLIPSYNC_BUFFER_TTL_SECS", default_value_t = 900)]
    pub buffer_ttl_secs: u64,

    #[arg(long, env = "CLIPSYNC_MAX_CONNS_PER_IP", default_value_t = 32)]
    pub max_conns_per_ip: usize,

    #[arg(long, env = "CLIPSYNC_METRICS_TOKEN")]
    pub metrics_token: Option<String>,
}

impl Default for RelayConfig {
    fn default() -> Self {
        Self {
            bind: "127.0.0.1:8443".parse().unwrap(),
            tls_mode: TlsMode::Proxy,
            tls_cert: None,
            tls_key: None,
            buffer_max_msgs: 5,
            buffer_max_bytes: 8 * 1024 * 1024,
            buffer_ttl_secs: 900,
            max_conns_per_ip: 32,
            metrics_token: None,
        }
    }
}
