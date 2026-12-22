//! Settlement deduplication: which payments this facilitator has already
//! submitted, or is submitting right now.
//!
//! The facilitator pays the fee on every submission, so a repeated `/settle`
//! must never reach the network twice. A payment is identified by its
//! authorization entry's `(payer, nonce)`, the pair Soroban itself consumes,
//! rather than by the client's envelope, whose placeholder fields can be
//! varied without invalidating the signature.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::error::X402Error;
use crate::types::SettlementResponse;

/// Below this many records the in-memory store never sweeps.
const MIN_SWEEP_LEN: usize = 1_024;

/// Identifies one payment: the authorization entry's credential address and
/// nonce.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SettlementKey {
    /// The payer's strkey address.
    pub payer: String,
    /// The authorization entry's nonce.
    pub nonce: i64,
}

/// How far a claimed payment has progressed.
#[derive(Debug, Clone)]
pub enum SettlementState {
    /// Claimed by a `settle` call that has not broadcast anything yet.
    InFlight,
    /// A transaction with this hash was, or was about to be, broadcast; its
    /// outcome is not known yet. Must never be submitted again.
    Submitted { transaction: String },
    /// The final on-chain outcome, returned as-is to every repeat.
    Settled(SettlementResponse),
}

/// What a [`SettlementStore`] holds for one [`SettlementKey`].
#[derive(Debug, Clone)]
pub struct SettlementRecord {
    /// Digest of the signed entry and payment requirements. A request that
    /// reuses a key with a different fingerprint is not the same payment and
    /// must not be given the recorded outcome.
    pub fingerprint: String,
    pub state: SettlementState,
}

/// Records which payments were already settled, so a repeat costs no fee.
///
/// [`InMemorySettlementStore`] is the default. It covers one `Facilitator` in
/// one process; to deduplicate across processes or restarts, implement this
/// over shared storage. Methods are synchronous and should be quick.
/// Errors fail closed: nothing is submitted without a recorded claim.
pub trait SettlementStore: Send + Sync {
    /// Returns the record for `key`, if any.
    ///
    /// # Errors
    ///
    /// Returns [`X402Error::SettlementStoreFailed`] if the store is unavailable.
    fn get(&self, key: &SettlementKey) -> Result<Option<SettlementRecord>, X402Error>;

    /// Atomically inserts an [`SettlementState::InFlight`] record if `key` is
    /// absent. Returns `None` when this caller now owns the payment, or the
    /// existing record otherwise.
    ///
    /// The record must be kept for at least `retain_for`, after which the
    /// authorization entry has expired and cannot be settled again.
    ///
    /// # Errors
    ///
    /// Returns [`X402Error::SettlementStoreFailed`] if the store is unavailable.
    fn claim(
        &self,
        key: &SettlementKey,
        fingerprint: &str,
        retain_for: Duration,
    ) -> Result<Option<SettlementRecord>, X402Error>;

    /// Replaces the state of an existing record.
    ///
    /// # Errors
    ///
    /// Returns [`X402Error::SettlementStoreFailed`] if the store is unavailable.
    fn update(&self, key: &SettlementKey, state: SettlementState) -> Result<(), X402Error>;

    /// Removes a claim whose payment was definitely not submitted, so that it
    /// can be attempted again.
    ///
    /// # Errors
    ///
    /// Returns [`X402Error::SettlementStoreFailed`] if the store is unavailable.
    fn release(&self, key: &SettlementKey) -> Result<(), X402Error>;
}

#[derive(Debug)]
struct StoredRecord {
    record: SettlementRecord,
    /// `None` if the retention period overflows the clock: keep forever.
    expires_at: Option<Instant>,
}

#[derive(Debug, Default)]
struct Records {
    by_key: HashMap<SettlementKey, StoredRecord>,
    sweep_at: usize,
}

/// The default, single-process [`SettlementStore`]. Records are dropped some
/// time after their retention period, so memory use follows recent traffic.
#[derive(Debug, Default)]
pub struct InMemorySettlementStore {
    records: Mutex<Records>,
}

impl InMemorySettlementStore {
    fn lock(&self) -> MutexGuard<'_, Records> {
        // Every critical section leaves the map consistent, so a panic
        // elsewhere while holding the lock does not invalidate it.
        self.records.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl SettlementStore for InMemorySettlementStore {
    fn get(&self, key: &SettlementKey) -> Result<Option<SettlementRecord>, X402Error> {
        Ok(self.lock().by_key.get(key).map(|s| s.record.clone()))
    }

    fn claim(
        &self,
        key: &SettlementKey,
        fingerprint: &str,
        retain_for: Duration,
    ) -> Result<Option<SettlementRecord>, X402Error> {
        let mut records = self.lock();
        if let Some(existing) = records.by_key.get(key) {
            return Ok(Some(existing.record.clone()));
        }
        let now = Instant::now();
        if records.by_key.len() >= records.sweep_at.max(MIN_SWEEP_LEN) {
            records
                .by_key
                .retain(|_, s| s.expires_at.is_none_or(|at| at > now));
            // Doubling keeps the sweep's cost amortized over the inserts.
            records.sweep_at = records.by_key.len().saturating_mul(2);
        }
        records.by_key.insert(
            key.clone(),
            StoredRecord {
                record: SettlementRecord {
                    fingerprint: fingerprint.to_string(),
                    state: SettlementState::InFlight,
                },
                expires_at: now.checked_add(retain_for),
            },
        );
        Ok(None)
    }

    fn update(&self, key: &SettlementKey, state: SettlementState) -> Result<(), X402Error> {
        match self.lock().by_key.get_mut(key) {
            Some(stored) => {
                stored.record.state = state;
                Ok(())
            }
            None => Err(X402Error::SettlementStoreFailed {
                reason: "no claim is recorded for this payment".to_string(),
            }),
        }
    }

    fn release(&self, key: &SettlementKey) -> Result<(), X402Error> {
        self.lock().by_key.remove(key);
        Ok(())
    }
}

/// Releases an unsubmitted claim when dropped, including when the `settle`
/// future is cancelled (an HTTP server dropping a disconnected request).
/// Disarmed just before broadcasting: from then on the payment may land.
pub(crate) struct ClaimGuard<'s> {
    store: &'s dyn SettlementStore,
    key: &'s SettlementKey,
    pub(crate) armed: bool,
}

impl<'s> ClaimGuard<'s> {
    pub(crate) fn new(store: &'s dyn SettlementStore, key: &'s SettlementKey) -> Self {
        Self {
            store,
            key,
            armed: true,
        }
    }
}

impl Drop for ClaimGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            // Nothing can be reported from a destructor; a claim that fails
            // to release only blocks this one payment, which fails closed.
            let _ = self.store.release(self.key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(nonce: i64) -> SettlementKey {
        SettlementKey {
            payer: "G".to_string(),
            nonce,
        }
    }

    #[test]
    fn only_the_first_claim_wins_until_released() {
        let store = InMemorySettlementStore::default();
        let hour = Duration::from_secs(3_600);
        assert!(store.claim(&key(1), "a", hour).unwrap().is_none());
        let existing = store.claim(&key(1), "b", hour).unwrap().expect("claimed");
        assert_eq!(existing.fingerprint, "a");
        store.release(&key(1)).unwrap();
        assert!(store.claim(&key(1), "b", hour).unwrap().is_none());
    }

    #[test]
    fn expired_records_are_swept_and_live_ones_kept() {
        let store = InMemorySettlementStore::default();
        store
            .claim(&key(-1), "live", Duration::from_secs(3_600))
            .unwrap();
        for nonce in 0..MIN_SWEEP_LEN as i64 {
            store.claim(&key(nonce), "old", Duration::ZERO).unwrap();
        }
        assert!(store.lock().by_key.len() < MIN_SWEEP_LEN);
        assert!(store.get(&key(-1)).unwrap().is_some());
    }

    #[test]
    fn updating_an_unclaimed_payment_fails_closed() {
        let store = InMemorySettlementStore::default();
        assert!(matches!(
            store.update(&key(1), SettlementState::InFlight),
            Err(X402Error::SettlementStoreFailed { .. })
        ));
    }
}
