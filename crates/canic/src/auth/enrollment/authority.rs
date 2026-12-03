use super::{Error, FRESHNESS_NS, Grant, RECEIPT_NS, Request, Snapshot, types::Principal};

use sha2::{Digest, Sha256};

const RECORD_LIMITS: ic_wire::Limits = ic_wire::Limits {
    bytes: 2 * super::LIMITS.bytes + 128,
    allocation: 2 * super::LIMITS.allocation + 1024,
    nodes: 2 * super::LIMITS.nodes + 16,
    depth: super::LIMITS.depth + 2,
};

/// Retained authority for one receiver, including its last replayable pull.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Authority {
    row: Original,
    generation: u64,
    replacement: Option<[u8; 32]>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Original {
    grant: Grant,
    revision: u64,
    revoked: bool,
    observed_at_ns: u64,
    last: Option<Snapshot>,
}
impl Authority {
    /// Admit a first explicit grant on a genuinely fresh authority only.
    pub fn new(grant: Grant, now_ns: u64) -> Result<Self, Error> {
        grant.validate()?;
        if now_ns < grant.not_before_ns || now_ns >= grant.expires_at_ns {
            return Err(Error::Expired);
        }
        Ok(Self {
            generation: 1,
            replacement: None,
            row: Original {
                grant,
                revision: 0,
                revoked: false,
                observed_at_ns: now_ns,
                last: None,
            },
        })
    }

    /// Seal the complete receiver row for a compatible Root upgrade.
    /// # Errors
    /// Returns an error when the record exceeds its stable budget.
    pub fn checkpoint(&self) -> Result<Vec<u8>, Error> {
        let bytes = if self.replacement.is_some() {
            let mut bytes = b"CARG".to_vec();
            bytes.extend(
                crate::wire::encode(self, ic_wire::Encoding::Payload, RECORD_LIMITS)
                    .map_err(|_| Error::Invalid)?,
            );
            Ok(bytes)
        } else {
            crate::wire::encode(&self.row, ic_wire::Encoding::Payload, RECORD_LIMITS)
        }
        .map_err(|_| Error::Invalid)?;
        let mut sealed = Sha256::digest(&bytes).to_vec();
        sealed.extend(bytes);
        Ok(sealed)
    }

    /// Reopen a sealed row under the original receiver key.
    /// # Errors
    /// Refuses a damaged record, a changed receiver, or inconsistent replay state.
    pub fn reopen(receiver: Principal, bytes: &[u8]) -> Result<Self, Error> {
        let (hash, payload) = bytes.split_at_checked(32).ok_or(Error::Invalid)?;
        if payload.strip_prefix(b"CARG").unwrap_or(payload).len() > RECORD_LIMITS.bytes
            || hash != &Sha256::digest(payload)[..]
        {
            return Err(Error::Invalid);
        }
        let authority: Self = if let Some(bytes) = payload.strip_prefix(b"CARG") {
            crate::wire::decode(bytes, ic_wire::Encoding::Payload, RECORD_LIMITS)
                .map_err(|_| Error::Invalid)?
        } else {
            let row: Original =
                crate::wire::decode(payload, ic_wire::Encoding::Payload, RECORD_LIMITS)
                    .map_err(|_| Error::Invalid)?;
            Self {
                generation: if row.revoked { 2 } else { 1 },
                row,
                replacement: None,
            }
        };
        let row = &authority.row;
        if authority.generation == 0 {
            return Err(Error::Invalid);
        }
        row.grant.validate()?;
        if row.grant.receiver != receiver || row.observed_at_ns < row.grant.not_before_ns {
            return Err(Error::Binding);
        }
        match &row.last {
            None if row.revision == 0 || authority.replacement.is_some() => (),
            Some(s)
                if s.revision != 0
                    && s.revision == row.revision
                    && s.grant == row.grant
                    && (!s.revoked || row.revoked)
                    && s.generation
                        == authority.generation - u64::from(row.revoked && !s.revoked)
                    && s.request.challenge != [0; 32]
                    && s.issued_at_ns >= row.grant.not_before_ns
                    && s.issued_at_ns < row.grant.expires_at_ns
                    && s.issued_at_ns <= row.observed_at_ns
                    && s.request.receipt_deadline_ns > s.issued_at_ns
                    && s.request.receipt_deadline_ns - s.issued_at_ns <= RECEIPT_NS
                    && s.expires_at_ns
                        == s.issued_at_ns
                            .saturating_add(FRESHNESS_NS)
                            .min(row.grant.expires_at_ns) => {}
            _ => return Err(Error::Invalid),
        }
        Ok(authority)
    }

    /// Current grant and generation, for synchronizing a pool-bound receiver.
    #[must_use]
    pub fn current_grant(&self) -> (&Grant, u64, bool) {
        (&self.row.grant, self.generation, self.row.revoked)
    }

    /// Whether this exact snapshot can still acknowledge the receiver's first installation.
    #[must_use]
    pub fn accepts_confirmation(&self, request: Request, now: u64) -> bool {
        !self.row.revoked
            && now < request.receipt_deadline_ns
            && self.row.last.as_ref().is_some_and(|s| {
                s.request == request
                    && !s.revoked
                    && now < s.expires_at_ns
                    && s.generation == self.generation
            })
    }

    /// Exact configuration retry never replaces a grant or revives its key.
    pub fn matches(&self, grant: &Grant) -> Result<(), Error> {
        if self.row.grant == *grant {
            Ok(())
        } else {
            Err(Error::Conflict)
        }
    }

    /// Replace an exact nonrevoked grant. The caller checks retired key history.
    /// Returns true when the grant changed, false for an exact committed retry.
    /// # Errors
    /// Refuses stale approvals, invalid keys, expired deadlines and namespace changes.
    pub fn replace(&mut self, input: &super::Replacement, now: u64) -> Result<bool, Error> {
        self.observe(now)?;
        let approval = super::digest(&(super::CHANGE_ACCESS, input))?;
        if self.row.revoked {
            return Err(Error::Conflict);
        }
        if self.replacement == Some(approval) {
            return Ok(false);
        }
        self.matches(&input.previous)?;
        if self.generation != input.generation {
            return Err(Error::Conflict);
        }
        if input.expires_at_ns <= now || input.expires_at_ns < self.row.grant.expires_at_ns {
            return Err(Error::Expired);
        }
        let mut next = self.row.grant.clone();
        next.key = input.key;
        next.expires_at_ns = input.expires_at_ns;
        if next == self.row.grant {
            return Err(Error::Conflict);
        }
        next.validate()?;
        self.generation = self.generation.checked_add(1).ok_or(Error::Closed)?;
        self.row.grant = next;
        self.row.last = None;
        self.replacement = Some(approval);
        Ok(true)
    }

    /// Terminal retirement, authorized by the containing Root's real controller.
    pub fn revoke(&mut self, now_ns: u64) -> Result<(), Error> {
        self.observe(now_ns)?;
        if !self.row.revoked {
            self.generation = self.generation.checked_add(1).ok_or(Error::Closed)?;
            self.row.revoked = true;
        }
        Ok(())
    }

    /// Construct for the actual calling receiver. Exact retries retain their
    /// bytes and deadline unless revocation superseded the original authority.
    pub fn snapshot(
        &mut self,
        caller: Principal,
        request: Request,
        now_ns: u64,
    ) -> Result<Snapshot, Error> {
        self.observe(now_ns)?;
        if caller != self.row.grant.receiver {
            return Err(Error::Binding);
        }
        if request.challenge == [0; 32] {
            return Err(Error::Invalid);
        }
        let remaining = request
            .receipt_deadline_ns
            .checked_sub(now_ns)
            .ok_or(Error::Expired)?;
        if remaining == 0 {
            return Err(Error::Expired);
        }
        if remaining > RECEIPT_NS {
            return Err(Error::Invalid);
        }
        if now_ns >= self.row.grant.expires_at_ns {
            return Err(Error::Expired);
        }
        if let Some(old) = &self.row.last {
            if old.request == request {
                if old.revoked != self.row.revoked {
                    return Err(Error::Conflict);
                }
                if now_ns >= old.expires_at_ns {
                    return Err(Error::Expired);
                }
                return Ok(old.clone());
            }
            if old.request.challenge == request.challenge {
                return Err(Error::Conflict);
            }
        }
        let revision = self.row.revision.checked_add(1).ok_or(Error::Closed)?;
        let snapshot = Snapshot {
            grant: self.row.grant.clone(),
            request,
            revision,
            generation: self.generation,
            revoked: self.row.revoked,
            issued_at_ns: now_ns,
            expires_at_ns: now_ns
                .saturating_add(FRESHNESS_NS)
                .min(self.row.grant.expires_at_ns),
        };
        snapshot.metadata()?;
        self.row.last = Some(snapshot.clone());
        self.row.revision = revision;
        Ok(snapshot)
    }

    fn observe(&mut self, now_ns: u64) -> Result<(), Error> {
        if now_ns < self.row.observed_at_ns {
            return Err(Error::Invalid);
        }
        self.row.observed_at_ns = now_ns;
        Ok(())
    }
}
