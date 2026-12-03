use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

pub(crate) const HOST_IDLE_TIMEOUT: Duration = Duration::from_secs(8);
const VIEWER_IDLE_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_OUTSTANDING: usize = 10;

/// Tracks round trips with a monotonic clock. The value echoed by the peer is an opaque ID.
pub(crate) struct SessionHeartbeat {
    last_response: Instant,
    next_id: u64,
    pending: VecDeque<(u64, Instant)>,
}

impl SessionHeartbeat {
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            last_response: now,
            next_id: 1,
            pending: VecDeque::with_capacity(MAX_OUTSTANDING),
        }
    }

    pub(crate) fn expired(&self, now: Instant) -> bool {
        now.duration_since(self.last_response) >= VIEWER_IDLE_TIMEOUT
    }

    pub(crate) fn ping(&mut self, now: Instant) -> u64 {
        if self.pending.len() == MAX_OUTSTANDING {
            self.pending.pop_front();
        }
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        self.pending.push_back((id, now));
        id
    }

    pub(crate) fn acknowledge(&mut self, id: u64, now: Instant) -> Option<u32> {
        let index = self.pending.iter().position(|(sent, _)| *sent == id)?;
        let (_, timestamp) = self.pending.remove(index)?;
        self.last_response = now;
        Some(
            now.duration_since(timestamp)
                .as_millis()
                .min(u32::MAX as u128) as u32,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_pending_reply_extends_liveness_and_uses_elapsed_time() {
        let start = Instant::now();
        let mut heartbeat = SessionHeartbeat::new(start);
        let ping = heartbeat.ping(start);
        let now = start + Duration::from_millis(1800);
        assert_eq!(heartbeat.acknowledge(ping, now), Some(1800));
        let deadline = now + VIEWER_IDLE_TIMEOUT;
        assert_eq!(heartbeat.acknowledge(ping, deadline), None);
        assert!(heartbeat.expired(deadline));
    }
}
