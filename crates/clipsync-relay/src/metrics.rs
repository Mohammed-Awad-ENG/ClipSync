use prometheus_client::{
    encoding::text::encode,
    metrics::{counter::Counter, gauge::Gauge},
    registry::Registry,
};

pub struct RelayMetrics {
    registry: Registry,
    pub active_connections: Gauge,
    pub active_rooms: Gauge,
    pub frames_forwarded: Counter,
    pub auth_failures: Counter,
    pub active_pair_sessions: Gauge,
}

impl Default for RelayMetrics {
    fn default() -> Self {
        Self::new()
    }
}

impl RelayMetrics {
    pub fn new() -> Self {
        let mut registry = Registry::default();

        let active_connections = Gauge::default();
        let active_rooms = Gauge::default();
        let frames_forwarded = Counter::default();
        let auth_failures = Counter::default();
        let active_pair_sessions = Gauge::default();

        registry.register(
            "clipsync_active_connections",
            "Number of active authenticated WebSocket connections",
            active_connections.clone(),
        );
        registry.register(
            "clipsync_active_rooms",
            "Number of active rooms",
            active_rooms.clone(),
        );
        registry.register(
            "clipsync_frames_forwarded",
            "Total encrypted frames forwarded",
            frames_forwarded.clone(),
        );
        registry.register(
            "clipsync_auth_failures",
            "Total failed WebSocket authentications",
            auth_failures.clone(),
        );
        registry.register(
            "clipsync_active_pair_sessions",
            "Number of active pairing sessions",
            active_pair_sessions.clone(),
        );

        Self {
            registry,
            active_connections,
            active_rooms,
            frames_forwarded,
            auth_failures,
            active_pair_sessions,
        }
    }

    pub fn render(&self) -> String {
        let mut buf = String::new();
        let _ = encode(&mut buf, &self.registry);
        buf
    }
}
