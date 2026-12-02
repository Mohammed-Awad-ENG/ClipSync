use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::str::FromStr;

use clap::{Parser, ValueEnum};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrustedProxy {
    V4 { net: u32, mask: u32 },
    V6 { net: u128, mask: u128 },
}

impl TrustedProxy {
    pub fn contains(&self, ip: IpAddr) -> bool {
        match (self, ip) {
            (TrustedProxy::V4 { net, mask }, IpAddr::V4(v4)) => (u32::from(v4) & *mask) == *net,
            (TrustedProxy::V6 { net, mask }, IpAddr::V6(v6)) => (u128::from(v6) & *mask) == *net,
            _ => false,
        }
    }
}

impl FromStr for TrustedProxy {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let trimmed = s.trim();
        if let Some((ip_str, prefix_str)) = trimmed.split_once('/') {
            let prefix: u32 = prefix_str
                .parse()
                .map_err(|_| format!("invalid CIDR prefix in '{trimmed}'"))?;
            let ip: IpAddr = ip_str
                .parse()
                .map_err(|_| format!("invalid IP in '{trimmed}'"))?;
            match ip {
                IpAddr::V4(v4) => {
                    if prefix > 32 {
                        return Err(format!("IPv4 prefix > 32 in '{trimmed}'"));
                    }
                    let mask = if prefix == 0 {
                        0
                    } else {
                        u32::MAX << (32 - prefix)
                    };
                    Ok(TrustedProxy::V4 {
                        net: u32::from(v4) & mask,
                        mask,
                    })
                }
                IpAddr::V6(v6) => {
                    if prefix > 128 {
                        return Err(format!("IPv6 prefix > 128 in '{trimmed}'"));
                    }
                    let mask = if prefix == 0 {
                        0
                    } else {
                        u128::MAX << (128 - prefix)
                    };
                    Ok(TrustedProxy::V6 {
                        net: u128::from(v6) & mask,
                        mask,
                    })
                }
            }
        } else {
            let ip: IpAddr = trimmed
                .parse()
                .map_err(|_| format!("invalid trusted proxy IP '{trimmed}'"))?;
            match ip {
                IpAddr::V4(v4) => Ok(TrustedProxy::V4 {
                    net: u32::from(v4),
                    mask: u32::from(Ipv4Addr::BROADCAST),
                }),
                IpAddr::V6(v6) => Ok(TrustedProxy::V6 {
                    net: u128::from(v6),
                    mask: u128::from(Ipv6Addr::from(u128::MAX)),
                }),
            }
        }
    }
}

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

    #[arg(long, env = "CLIPSYNC_TRUSTED_PROXIES", value_delimiter = ',')]
    pub trusted_proxies: Vec<TrustedProxy>,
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
            trusted_proxies: Vec::new(),
        }
    }
}
