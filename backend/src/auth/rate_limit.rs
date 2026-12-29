//! Bounded, process-local credential rate limiting.

use std::{
    collections::{HashMap, HashSet},
    hash::Hash,
    net::IpAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use crate::error::HttpError;

/// Maximum number of tracked keys per counter map.
const MAX_KEYS: usize = 4096;
/// Duration of each per-key request budget.
const WINDOW: Duration = Duration::from_secs(60);

/// Shared login and registration attempt budgets.
#[derive(Clone)]
pub(crate) struct AuthLimits {
    /// Exact direct peers trusted to supply an overwritten client IP.
    trusted_proxy_ips: Arc<HashSet<IpAddr>>,
    /// Tracks all credential submission attempts by the resolved client IP.
    by_ip: Arc<Mutex<Windows<Option<IpAddr>>>>,
    /// Tracks login attempts by normalized email.
    by_email: Arc<Mutex<Windows<String>>>,
}

/// Applies the process-local budgets without awaiting under a lock.
impl AuthLimits {
    /// Build the attempt counters with default limits and the given trusted peers.
    pub(crate) fn new(trusted_proxy_ips: HashSet<IpAddr>) -> Self {
        Self {
            trusted_proxy_ips: Arc::new(trusted_proxy_ips),
            by_ip: Arc::new(Mutex::new(Windows::new(30))),
            by_email: Arc::new(Mutex::new(Windows::new(10))),
        }
    }

    /// Check whether this direct socket peer is authorized to supply the client IP.
    pub(super) fn trusts_proxy(&self, peer: IpAddr) -> bool {
        self.trusted_proxy_ips.contains(&peer)
    }

    /// Count a registration or login request against its resolved address.
    ///
    /// In-process callers without connection metadata share a single budget.
    pub(super) fn ip(&self, ip: Option<IpAddr>) -> Result<(), HttpError> {
        self.by_ip
            .lock()
            .map_err(|_| HttpError::Internal)?
            .attempt(ip, Instant::now())
    }

    /// Count a login request against its normalized email.
    pub(super) fn email(&self, normalized: String) -> Result<(), HttpError> {
        self.by_email
            .lock()
            .map_err(|_| HttpError::Internal)?
            .attempt(normalized, Instant::now())
    }

    /// Release expired keys even when requests are idle.
    pub(crate) fn prune(&self) {
        let now = Instant::now();
        if let Ok(mut by_ip) = self.by_ip.lock() {
            by_ip.prune(now);
        }
        if let Ok(mut by_email) = self.by_email.lock() {
            by_email.prune(now);
        }
    }
}

/// Stores a bounded set of per-key windows.
struct Windows<K> {
    /// Number of attempts allowed per window.
    limit: u8,
    /// Active counters and their respective deadlines.
    entries: HashMap<K, Window>,
    /// Earliest time any existing entry can expire.
    next_expiry: Option<Instant>,
}

/// An attempt counter that resets once its deadline passes.
struct Window {
    /// Number of attempts counted so far.
    count: u8,
    /// Time when the budget replenishes.
    deadline: Instant,
}

/// Provides per-key windows with capacity pressure backoff.
impl<K: Eq + Hash> Windows<K> {
    /// Build an empty counter map.
    fn new(limit: u8) -> Self {
        Self {
            limit,
            entries: HashMap::new(),
            next_expiry: None,
        }
    }

    /// Remove expired entries and track when the next can expire.
    fn prune(&mut self, now: Instant) {
        self.entries.retain(|_, entry| entry.deadline > now);
        self.next_expiry = self.entries.values().map(|entry| entry.deadline).min();
    }

    /// Consume one attempt or report when a request can be retried.
    fn attempt(&mut self, key: K, now: Instant) -> Result<(), HttpError> {
        if let Some(window) = self.entries.get_mut(&key) {
            if window.deadline <= now {
                *window = Window {
                    count: 1,
                    deadline: now + WINDOW,
                };
            } else if window.count >= self.limit {
                return Err(retry_after(window.deadline - now));
            } else {
                window.count += 1;
            }
            return Ok(());
        }

        if self.entries.len() == MAX_KEYS {
            if self.next_expiry.is_some_and(|deadline| deadline <= now) {
                self.prune(now);
            }
            if self.entries.len() == MAX_KEYS {
                return Err(HttpError::CapacityUnavailable);
            }
        }
        let deadline = now + WINDOW;
        self.next_expiry = Some(self.next_expiry.map_or(deadline, |next| next.min(deadline)));
        self.entries.insert(key, Window { count: 1, deadline });
        Ok(())
    }
}

/// Round the retry delay up to a whole positive second for the HTTP header.
fn retry_after(duration: Duration) -> HttpError {
    let seconds = duration.as_secs() + u64::from(duration.subsec_nanos() > 0);
    HttpError::RateLimited(seconds.max(1))
}

#[cfg(test)]
mod tests {
    //! Exercise independent attempt budgets and key capacity.

    use super::*;

    #[test]
    fn resets_only_the_budget_that_has_expired() {
        let mut windows = Windows::new(1);
        let start = Instant::now();
        assert!(windows.attempt("first", start).is_ok());
        assert!(
            windows
                .attempt("second", start + Duration::from_secs(1))
                .is_ok()
        );
        assert!(matches!(
            windows.attempt("first", start),
            Err(HttpError::RateLimited(60))
        ));
        assert!(windows.attempt("first", start + WINDOW).is_ok());
        assert!(matches!(
            windows.attempt("second", start + WINDOW),
            Err(HttpError::RateLimited(1))
        ));
    }

    #[test]
    fn key_capacity_never_evicts_live_budgets() {
        let mut windows = Windows::new(1);
        let start = Instant::now();
        for key in 0..MAX_KEYS {
            assert!(windows.attempt(key, start).is_ok());
        }
        assert!(matches!(
            windows.attempt(MAX_KEYS, start),
            Err(HttpError::CapacityUnavailable)
        ));
        assert!(matches!(
            windows.attempt(0, start),
            Err(HttpError::RateLimited(60))
        ));
        assert!(windows.attempt(MAX_KEYS, start + WINDOW).is_ok());
        assert_eq!(windows.entries.len(), 1);
    }
}
