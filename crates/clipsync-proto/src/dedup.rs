use std::{
    collections::{HashMap, HashSet, VecDeque},
    time::{Duration, Instant},
};

const MAX_SEEN_IDS: usize = 256;
const MAX_RECENT_APPLIED: usize = 16;
const APPLIED_ECHO_TTL: Duration = Duration::from_secs(5);

#[derive(Debug, Default)]
pub struct ClipDeduplicator {
    last_sent_hash: Option<String>,
    recent_applied: VecDeque<(String, Instant)>,
    seen_order: VecDeque<String>,
    seen_set: HashSet<String>,
    last_seq_by_sender: HashMap<String, (u64, u64)>,
}

impl ClipDeduplicator {
    pub fn new() -> Self {
        Self::default()
    }

    fn prune_recent_applied(&mut self) {
        let now = Instant::now();
        while let Some((_, ts)) = self.recent_applied.front() {
            if now.duration_since(*ts) > APPLIED_ECHO_TTL {
                self.recent_applied.pop_front();
            } else {
                break;
            }
        }
    }

    fn is_recently_applied(&self, sha256: &str) -> bool {
        let now = Instant::now();
        self.recent_applied
            .iter()
            .any(|(h, ts)| h == sha256 && now.duration_since(*ts) <= APPLIED_ECHO_TTL)
    }

    pub fn should_send(&self, sha256: &str) -> bool {
        if self.last_sent_hash.as_deref() == Some(sha256) {
            return false;
        }
        if self.is_recently_applied(sha256) {
            return false;
        }
        true
    }

    pub fn record_sent(&mut self, sha256: String) {
        self.last_sent_hash = Some(sha256);
    }

    pub fn should_apply(
        &self,
        msg_id: &str,
        sender_id: &str,
        epoch: u64,
        seq: u64,
        sha256: &str,
    ) -> bool {
        if self.seen_set.contains(msg_id) {
            return false;
        }
        if self.is_recently_applied(sha256) {
            return false;
        }
        if let Some(&(prev_epoch, prev_seq)) = self.last_seq_by_sender.get(sender_id) {
            if epoch < prev_epoch || (epoch == prev_epoch && seq <= prev_seq) {
                return false;
            }
        }
        true
    }

    pub fn record_applied(
        &mut self,
        msg_id: String,
        sender_id: String,
        epoch: u64,
        seq: u64,
        sha256: String,
    ) {
        self.prune_recent_applied();
        if self.seen_set.insert(msg_id.clone()) {
            self.seen_order.push_back(msg_id);
            if self.seen_order.len() > MAX_SEEN_IDS {
                if let Some(oldest) = self.seen_order.pop_front() {
                    self.seen_set.remove(&oldest);
                }
            }
        }
        self.last_seq_by_sender.insert(sender_id, (epoch, seq));
        if self.recent_applied.len() >= MAX_RECENT_APPLIED {
            self.recent_applied.pop_front();
        }
        self.recent_applied.push_back((sha256, Instant::now()));
    }
}
