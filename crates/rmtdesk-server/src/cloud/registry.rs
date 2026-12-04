use std::collections::{hash_map::Entry, HashMap};
use std::time::Duration;

use rand::{rngs::OsRng, RngCore};
use rmtdesk_proto::identity::DeviceId;
use rmtdesk_proto::signaling::{OsKind, ServerToClient, SignalingErrorCode};
use subtle::ConstantTimeEq;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::Instant;

use super::{pair_error, DevicePolicy};

const PAIR_TTL: Duration = Duration::from_secs(25);
const MAX_PENDING: usize = 512;
const MAX_SESSIONS_PER_DEVICE: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Registration {
    id: DeviceId,
    generation: u64,
}

struct OnlineDevice {
    registration: Registration,
    os: OsKind,
    outgoing: mpsc::Sender<ServerToClient>,
    // Replacing or revoking a registration drops this sender and stops its reader.
    _kick: oneshot::Sender<()>,
}

struct Participant {
    registration: Registration,
    ticket: Option<[u8; 32]>,
}

struct PendingPair<Peer> {
    viewer: Participant,
    host: Participant,
    expires: Instant,
    waiting: Option<oneshot::Sender<(Peer, RelayLease)>>,
}

impl<Peer> PendingPair<Peer> {
    fn devices(&self) -> [DeviceId; 2] {
        [self.viewer.registration.id, self.host.registration.id]
    }

    fn abandoned(&self) -> bool {
        self.waiting
            .as_ref()
            .is_some_and(oneshot::Sender::is_closed)
    }
}

pub(super) struct RelayLease {
    generation: u64,
    pub(super) revoked: watch::Receiver<bool>,
}

pub(super) enum RelayRendezvous<Peer> {
    Wait(oneshot::Receiver<(Peer, RelayLease)>, Instant),
    Join(oneshot::Sender<(Peer, RelayLease)>, RelayLease),
}

struct ActiveRelay {
    generation: u64,
    devices: [DeviceId; 2],
    revoked: watch::Sender<bool>,
}

pub(super) struct Registry<Peer> {
    policy: HashMap<DeviceId, DevicePolicy>,
    devices: HashMap<DeviceId, OnlineDevice>,
    pending: HashMap<u64, PendingPair<Peer>>,
    active: HashMap<u64, ActiveRelay>,
    // Pending and active sessions share the same quota until the sockets close.
    slots: HashMap<DeviceId, usize>,
    next_generation: u64,
}

impl<Peer> Registry<Peer> {
    pub(super) fn new(policy: HashMap<DeviceId, DevicePolicy>) -> Self {
        Self {
            policy,
            devices: HashMap::new(),
            pending: HashMap::new(),
            active: HashMap::new(),
            slots: HashMap::new(),
            next_generation: 0,
        }
    }

    pub(super) fn allows_key(&self, id: DeviceId, key: &[u8; 32]) -> bool {
        self.policy.get(&id).is_some_and(|entry| &entry.key == key)
    }

    pub(super) fn apply_policy(&mut self, policy: HashMap<DeviceId, DevicePolicy>) {
        let previous = std::mem::replace(&mut self.policy, policy);
        let policy = &self.policy;
        let same_key = |id: DeviceId| {
            previous
                .get(&id)
                .zip(policy.get(&id))
                .is_some_and(|(old, new)| old.key == new.key)
        };
        let still_allowed = |[viewer, host]: [DeviceId; 2]| {
            same_key(viewer) && same_key(host) && can_pair(policy, viewer, host)
        };
        self.devices.retain(|&id, _| same_key(id));
        for relay in self.active.values() {
            if !still_allowed(relay.devices) {
                relay.revoked.send_replace(true);
            }
        }
        self.pending.retain(|_, pair| {
            let keep = still_allowed(pair.devices());
            if !keep {
                release_slots(&mut self.slots, pair.devices());
            }
            keep
        });
    }

    pub(super) fn register(
        &mut self,
        id: DeviceId,
        key: &[u8; 32],
        os: OsKind,
        outgoing: mpsc::Sender<ServerToClient>,
        kick: oneshot::Sender<()>,
    ) -> Option<Registration> {
        if !self.allows_key(id, key) {
            return None;
        }
        let registration = Registration {
            id,
            generation: self.advance_generation(),
        };
        if let Some(previous) = self.devices.insert(
            id,
            OnlineDevice {
                registration,
                os,
                outgoing,
                _kick: kick,
            },
        ) {
            self.remove_pending_for(previous.registration);
        }
        Some(registration)
    }

    pub(super) fn unregister(&mut self, registration: Registration) {
        if self.is_current(registration) {
            self.devices.remove(&registration.id);
            self.remove_pending_for(registration);
        }
    }

    pub(super) fn request_pair(
        &mut self,
        viewer: Registration,
        host: DeviceId,
        session_id: u64,
    ) -> ServerToClient {
        let offline = || {
            pair_error(
                session_id,
                SignalingErrorCode::PeerOffline,
                "未找到在线设备",
            )
        };
        let busy = || {
            pair_error(
                session_id,
                SignalingErrorCode::InvalidTarget,
                "共用服务繁忙，请稍后重试",
            )
        };
        let Some(viewer_device) = self
            .devices
            .get(&viewer.id)
            .filter(|entry| entry.registration == viewer)
        else {
            return offline();
        };
        if self
            .policy
            .get(&viewer.id)
            .is_some_and(|entry| !entry.can_connect)
        {
            return pair_error(
                session_id,
                SignalingErrorCode::Unauthorized,
                "本机未获云端发起连接权限",
            );
        }
        if !can_pair(&self.policy, viewer.id, host) {
            return offline();
        }
        let Some(host_device) = self.devices.get(&host) else {
            return offline();
        };
        if session_id == 0
            || self.pending.contains_key(&session_id)
            || self.active.contains_key(&session_id)
            || self.pending.len() >= MAX_PENDING
            || [viewer.id, host]
                .into_iter()
                .any(|id| self.slots.get(&id).copied().unwrap_or(0) >= MAX_SESSIONS_PER_DEVICE)
        {
            return busy();
        }
        // Reserve a bounded queue slot before generating tickets or allocating pair state.
        let queued = match host_device.outgoing.try_reserve() {
            Ok(queued) => queued,
            Err(mpsc::error::TrySendError::Full(_)) => return busy(),
            Err(mpsc::error::TrySendError::Closed(_)) => return offline(),
        };
        let host_os = host_device.os;
        let host_registration = host_device.registration;
        let mut viewer_ticket = [0; 32];
        let mut host_ticket = [0; 32];
        OsRng.fill_bytes(&mut viewer_ticket);
        OsRng.fill_bytes(&mut host_ticket);
        queued.send(ServerToClient::CloudIncomingPair {
            session_id,
            from_device_id: viewer.id,
            peer_os: viewer_device.os,
            ticket: host_ticket,
        });
        let pair = PendingPair {
            viewer: Participant {
                registration: viewer,
                ticket: Some(viewer_ticket),
            },
            host: Participant {
                registration: host_registration,
                ticket: Some(host_ticket),
            },
            expires: Instant::now() + PAIR_TTL,
            waiting: None,
        };
        for id in pair.devices() {
            *self.slots.entry(id).or_default() += 1;
        }
        self.pending.insert(session_id, pair);
        ServerToClient::CloudPairReady {
            session_id,
            target_device_id: host,
            peer_os: host_os,
            ticket: viewer_ticket,
        }
    }

    pub(super) fn redeem_ticket(
        &mut self,
        session_id: u64,
        ticket: &[u8; 32],
    ) -> Option<RelayRendezvous<Peer>> {
        let pair = self.pending.get_mut(&session_id)?;
        if pair.expires <= Instant::now() || pair.abandoned() {
            self.remove_pending(session_id);
            return None;
        }
        let party = [&mut pair.viewer, &mut pair.host]
            .into_iter()
            .find(|party| {
                party
                    .ticket
                    .as_ref()
                    .is_some_and(|expected| bool::from(expected.ct_eq(ticket)))
            })?;
        party.ticket.take();
        if let Some(waiter) = pair.waiting.take() {
            let devices = pair.devices();
            // Transfer the pair's quota rather than releasing it at promotion.
            self.pending.remove(&session_id);
            let generation = self.advance_generation();
            let (revoked, receiver) = watch::channel(false);
            self.active.insert(
                session_id,
                ActiveRelay {
                    generation,
                    devices,
                    revoked,
                },
            );
            Some(RelayRendezvous::Join(
                waiter,
                RelayLease {
                    generation,
                    revoked: receiver,
                },
            ))
        } else {
            let (sender, receiver) = oneshot::channel();
            pair.waiting = Some(sender);
            Some(RelayRendezvous::Wait(receiver, pair.expires))
        }
    }

    pub(super) fn remove_abandoned(&mut self, session_id: u64) {
        if self
            .pending
            .get(&session_id)
            .is_some_and(PendingPair::abandoned)
        {
            self.remove_pending(session_id);
        }
    }

    pub(super) fn end_relay(&mut self, session_id: u64, lease: &RelayLease) {
        if let Entry::Occupied(entry) = self.active.entry(session_id) {
            if entry.get().generation == lease.generation {
                release_slots(&mut self.slots, entry.remove().devices);
            }
        }
    }

    pub(super) fn reap(&mut self, now: Instant) {
        self.pending.retain(|_, pair| {
            let keep = pair.expires > now && !pair.abandoned();
            if !keep {
                release_slots(&mut self.slots, pair.devices());
            }
            keep
        });
        self.active.retain(|_, relay| {
            let keep = !relay.revoked.is_closed();
            if !keep {
                release_slots(&mut self.slots, relay.devices);
            }
            keep
        });
    }

    fn advance_generation(&mut self) -> u64 {
        self.next_generation = self.next_generation.wrapping_add(1);
        self.next_generation
    }

    fn is_current(&self, registration: Registration) -> bool {
        self.devices
            .get(&registration.id)
            .is_some_and(|device| device.registration == registration)
    }

    fn remove_pending(&mut self, session_id: u64) {
        if let Some(pair) = self.pending.remove(&session_id) {
            release_slots(&mut self.slots, pair.devices());
        }
    }

    fn remove_pending_for(&mut self, registration: Registration) {
        self.pending.retain(|_, pair| {
            let keep =
                pair.viewer.registration != registration && pair.host.registration != registration;
            if !keep {
                release_slots(&mut self.slots, pair.devices());
            }
            keep
        });
    }
}

fn release_slots(slots: &mut HashMap<DeviceId, usize>, devices: [DeviceId; 2]) {
    for id in devices {
        if let Entry::Occupied(mut count) = slots.entry(id) {
            if *count.get() == 1 {
                count.remove();
            } else {
                *count.get_mut() -= 1;
            }
        }
    }
}

fn can_pair(policy: &HashMap<DeviceId, DevicePolicy>, viewer: DeviceId, host: DeviceId) -> bool {
    viewer != host
        && policy
            .get(&viewer)
            .zip(policy.get(&host))
            .is_some_and(|(viewer, host)| {
                viewer.can_connect && host.can_share && viewer.group == host.group
            })
}
