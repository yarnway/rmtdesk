use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};

use super::super::{MAX_CONNS_PER_IP, MAX_TCP_CONNS};

const MAX_UNVERIFIED: usize = 128;
const MAX_UNVERIFIED_PER_IP: usize = 16;

#[derive(Default)]
struct Counts {
    total: usize,
    unverified: usize,
}

#[derive(Default)]
pub(super) struct Admission {
    all: Counts,
    addresses: HashMap<IpAddr, Counts>,
}

pub(super) struct ConnectionLimit {
    admission: Arc<Mutex<Admission>>,
    ip: IpAddr,
    unverified: bool,
}

impl ConnectionLimit {
    pub(super) fn take(admission: &Arc<Mutex<Admission>>, ip: IpAddr) -> Option<Self> {
        let mut limits = admission.lock().ok()?;
        if limits.all.total >= MAX_TCP_CONNS || limits.all.unverified >= MAX_UNVERIFIED {
            return None;
        }
        let counts = limits.addresses.entry(ip).or_default();
        if counts.total >= MAX_CONNS_PER_IP || counts.unverified >= MAX_UNVERIFIED_PER_IP {
            return None;
        }
        counts.total += 1;
        counts.unverified += 1;
        limits.all.total += 1;
        limits.all.unverified += 1;
        Some(Self {
            admission: Arc::clone(admission),
            ip,
            unverified: true,
        })
    }

    pub(super) fn verified(&mut self) {
        if !self.unverified {
            return;
        }
        let Ok(mut limits) = self.admission.lock() else {
            return;
        };
        self.unverified = false;
        limits.all.unverified -= 1;
        limits.addresses.get_mut(&self.ip).unwrap().unverified -= 1;
    }
}

impl Drop for ConnectionLimit {
    fn drop(&mut self) {
        if let Ok(mut limits) = self.admission.lock() {
            let counts = limits.addresses.get_mut(&self.ip).unwrap();
            counts.total -= 1;
            counts.unverified -= usize::from(self.unverified);
            if counts.total == 0 {
                limits.addresses.remove(&self.ip);
            }
            limits.all.total -= 1;
            limits.all.unverified -= usize::from(self.unverified);
        }
    }
}
