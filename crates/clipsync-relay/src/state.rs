use std::{
    collections::{HashMap, HashSet, VecDeque},
    net::IpAddr,
    sync::{atomic::AtomicU64, Arc},
    time::{Duration, Instant},
};

use axum::extract::ws::Message;
use bytes::Bytes;
use dashmap::DashMap;
use tokio::sync::{mpsc, Mutex};

use crate::{config::RelayConfig, metrics::RelayMetrics};

pub struct BufferedFrame {
    pub sender_id: [u8; 16],
    pub data: Bytes,
    pub stored_at: Instant,
    pub seen_by: HashSet<[u8; 16]>,
}

#[derive(Default)]
pub struct RoomInner {
    pub peers: HashMap<[u8; 16], (u64, mpsc::Sender<Message>)>,
    pub buffer: VecDeque<BufferedFrame>,
    pub buffered_bytes: usize,
}

impl RoomInner {
    pub fn prune_expired(&mut self, ttl: Duration) {
        let now = Instant::now();
        while let Some(front) = self.buffer.front() {
            if now.duration_since(front.stored_at) > ttl {
                if let Some(evicted) = self.buffer.pop_front() {
                    self.buffered_bytes = self.buffered_bytes.saturating_sub(evicted.data.len());
                }
            } else {
                break;
            }
        }
    }

    pub fn push_buffered(
        &mut self,
        sender_id: [u8; 16],
        data: Bytes,
        seen_by: HashSet<[u8; 16]>,
        max_msgs: usize,
        max_bytes: usize,
        ttl: Duration,
    ) {
        self.prune_expired(ttl);
        if data.len() > max_bytes || max_msgs == 0 {
            return;
        }
        while self.buffer.len() >= max_msgs || self.buffered_bytes + data.len() > max_bytes {
            if let Some(evicted) = self.buffer.pop_front() {
                self.buffered_bytes = self.buffered_bytes.saturating_sub(evicted.data.len());
            } else {
                break;
            }
        }
        self.buffered_bytes += data.len();
        self.buffer.push_back(BufferedFrame {
            sender_id,
            data,
            stored_at: Instant::now(),
            seen_by,
        });
    }
}

pub struct PairSession {
    pub initiator_tx: mpsc::Sender<Message>,
    pub initiator_pk_commit: String,
    pub initiator_device_name: String,
    pub joiner_tx: Option<mpsc::Sender<Message>>,
    pub created_at: Instant,
    pub failed_attempts: u8,
}

pub struct RelayState {
    pub config: RelayConfig,
    pub metrics: RelayMetrics,
    pub rooms: DashMap<[u8; 32], Arc<Mutex<RoomInner>>>,
    pub pair_sessions: DashMap<String, Arc<Mutex<PairSession>>>,
    pub pair_failures: DashMap<IpAddr, (u32, Instant)>,
    pub ip_conns: DashMap<IpAddr, usize>,
    pub next_conn_id: AtomicU64,
}

impl RelayState {
    pub fn new(config: RelayConfig) -> Arc<Self> {
        Arc::new(Self {
            config,
            metrics: RelayMetrics::new(),
            rooms: DashMap::new(),
            pair_sessions: DashMap::new(),
            pair_failures: DashMap::new(),
            ip_conns: DashMap::new(),
            next_conn_id: AtomicU64::new(1),
        })
    }

    pub fn is_pair_rate_limited(&self, ip: IpAddr) -> bool {
        if let Some(entry) = self.pair_failures.get(&ip) {
            let (count, since) = *entry.value();
            if since.elapsed() < Duration::from_secs(300) && count >= 10 {
                return true;
            }
        }
        false
    }

    pub fn record_pair_failure(&self, ip: IpAddr) {
        let mut entry = self.pair_failures.entry(ip).or_insert((0, Instant::now()));
        if entry.1.elapsed() >= Duration::from_secs(300) {
            *entry = (1, Instant::now());
        } else {
            entry.0 = entry.0.saturating_add(1);
        }
    }

    pub fn try_acquire_ip(self: &Arc<Self>, ip: IpAddr) -> Option<IpConnGuard> {
        let mut entry = self.ip_conns.entry(ip).or_insert(0);
        if *entry >= self.config.max_conns_per_ip {
            return None;
        }
        *entry += 1;
        Some(IpConnGuard {
            state: Arc::clone(self),
            ip,
        })
    }

    pub fn get_or_create_room(&self, room_id: [u8; 32]) -> Arc<Mutex<RoomInner>> {
        let room = self
            .rooms
            .entry(room_id)
            .or_insert_with(|| Arc::new(Mutex::new(RoomInner::default())))
            .clone();
        self.metrics.active_rooms.set(self.rooms.len() as i64);
        room
    }

    pub fn cleanup_room_if_empty(&self, room_id: &[u8; 32], room: &RoomInner) {
        if room.peers.is_empty() && room.buffer.is_empty() {
            self.rooms.remove(room_id);
            self.metrics.active_rooms.set(self.rooms.len() as i64);
        }
    }
}

pub struct IpConnGuard {
    state: Arc<RelayState>,
    ip: IpAddr,
}

impl Drop for IpConnGuard {
    fn drop(&mut self) {
        if let Some(mut entry) = self.state.ip_conns.get_mut(&self.ip) {
            *entry = entry.saturating_sub(1);
            if *entry == 0 {
                drop(entry);
                self.state.ip_conns.remove(&self.ip);
            }
        }
    }
}
