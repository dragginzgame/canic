//! Direct role proof issued for one caller, receiver and placement generation.
use crate::method::Contract;
use ic_platform_types::Principal;
use ic_wire as wire;
use serde::{Deserialize, Serialize};

/// Root role issuance or retirement refusal
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "inspection", derive(ic_wire::WireSchema))]
pub enum RoleError {
    /// Controller permission required.
    Unauthorized,
    /// IC entropy unavailable.
    EntropyUnavailable,
    /// Canister receiver required.
    InvalidReceiver,
    /// Caller has no ready role assignment.
    Unassigned,
    /// The original installation is currently unavailable.
    Unavailable,
    /// The retained grant and installation disagree.
    InvalidBinding,
    /// Issuance is still open for this generation.
    Open,
    /// Invalid role claim.
    InvalidClaim,
    /// Role issuance closed.
    Closed,
    /// Role key unavailable.
    KeyUnavailable,
    /// Invalid installation generation.
    InvalidGeneration,
    /// Shared shard required.
    NotShard,
    /// Assignment changed.
    GenerationChanged,
    /// Empty draining shard required.
    NotDrained,
    /// Retirement capacity exhausted.
    Capacity,
}

impl std::fmt::Display for RoleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unauthorized => "Controller permission required",
            Self::EntropyUnavailable => "IC entropy unavailable",
            Self::InvalidReceiver => "Canister receiver required",
            Self::Unassigned => "Caller has no ready role assignment",
            Self::Unavailable => "assignment unavailable",
            Self::InvalidBinding => "invalid placement binding",
            Self::Open => "role issuance remains open",
            Self::InvalidClaim => "Invalid role claim",
            Self::Closed => "role issuance closed",
            Self::KeyUnavailable => "Role key unavailable",
            Self::InvalidGeneration => "Invalid installation generation",
            Self::NotShard => "Shared shard required",
            Self::GenerationChanged => "Assignment changed",
            Self::NotDrained => "Empty draining shard required",
            Self::Capacity => "Retirement capacity exhausted",
        })
    }
}

impl std::error::Error for RoleError {}

/// Maximum lifetime and default retirement waiting period, in nanoseconds.
pub const LIFETIME_NS: u64 = 7_200_000_000_000;

/// Signed allocation identity under its issuing Root.
#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "inspection", derive(ic_wire::WireSchema))]
pub struct Claim {
    /// Root responsible for this allocation.
    pub root: Principal,
    /// Ready child that requested the proof.
    pub subject: Principal,
    /// Only receiver that may accept it.
    pub receiver: Principal,
    /// Canister type in the approved topology install frame.
    pub canister_type: String,
    /// Original creation operation digest.
    pub generation: wire::Bytes<32>,
    /// IC time at issuance.
    pub issued_at_ns: u64,
}

impl Claim {
    /// Exclusive expiration, fixed at issuance.
    /// # Errors
    /// Refuses an unrepresentable deadline.
    pub fn expiry(&self) -> Result<u64, &'static str> {
        self.issued_at_ns
            .checked_add(LIFETIME_NS)
            .ok_or("role proof deadline overflow")
    }

    #[cfg(feature = "role-verification")]
    fn check_time(&self) -> Result<(), &'static str> {
        let now = ic_platform_runtime::system::time();
        if now < self.issued_at_ns || now >= self.expiry()? {
            return Err("role refused");
        }
        Ok(())
    }

    /// Canonical, domain-separated Ed25519 signing input.
    /// # Errors
    /// Refuses an oversized claim or a malformed generation.
    pub fn signing_bytes(&self) -> Result<Vec<u8>, wire::Error> {
        if self.generation.as_slice().len() != 32 {
            return Err(wire::Error::Limit(wire::LimitKind::Field));
        }
        crate::wire::encode(
            self,
            wire::Encoding::Frame {
                method: wire::method_id("canic.role-proof.v1"),
                direction: wire::Direction::Response,
            },
            ic_wire::Limits {
                bytes: 512,
                allocation: 16_384,
                nodes: 128,
                depth: 8,
            },
        )
    }
}

/// Claim and detached Ed25519 signature.
pub type Proof = (Claim, wire::Bytes<64>);

///
/// CloseRoleIssuance
/// Controller approval to end renewal for one empty, drained allocation.
///

pub struct CloseRoleIssuance;

impl Contract for CloseRoleIssuance {
    const NAME: &'static str = "close_role_issuance";
    const ID: u64 = wire::method_id(Self::NAME);
    type Input = (Principal, wire::Bytes<32>);
    /// Original proof expiry ceiling in IC nanoseconds.
    type Output = Result<u64, RoleError>;
}

/// Recover the installing Root's stable Ed25519 public key.
pub struct PrepareRoleKey;
impl Contract for PrepareRoleKey {
    const NAME: &'static str = "prepare_role_key";
    const ID: u64 = wire::method_id(Self::NAME);
    type Input = ();
    type Output = Result<wire::Bytes<32>, RoleError>;
}

/// Observe the existing verifying key without creating an issuer.
pub struct ReadRoleKey;
impl Contract for ReadRoleKey {
    const NAME: &'static str = "read_role_key";
    const ID: u64 = wire::method_id("canic.root.read_role_key.v1");
    type Input = ();
    type Output = Option<wire::Bytes<32>>;
}

/// One replicated request by the actual shard for a proof addressed to a receiver.
pub struct Issue;
impl Contract for Issue {
    const NAME: &'static str = "issue_role_proof";
    const ID: u64 = wire::method_id(Self::NAME);
    type Input = Principal;
    type Output = Result<Proof, RoleError>;
}

/// A receiver's trusted installing Root and its approved Ed25519 verifying key.
#[cfg(feature = "role-verification")]
pub struct RoleVerifier {
    root: Principal,
    key: ic_platform::ed25519::VerifyingKey,
}

#[cfg(feature = "role-verification")]
impl RoleVerifier {
    /// Load the receiver's retained install pin. The caller supplies the Root
    /// from its trusted install context, never from the presented proof.
    /// # Errors
    /// Refuses a non-canister Root or an invalid or weak Ed25519 key.
    pub fn new(root: Principal, public_key: &[u8]) -> Result<Self, &'static str> {
        if root.as_slice().last() != Some(&1) {
            return Err("expected canister Root");
        }
        let key = ic_platform::ed25519::VerifyingKey::from_bytes(
            public_key.try_into().map_err(|_| "invalid role key")?,
        )
        .map_err(|_| "invalid role key")?;
        if key.is_weak() {
            return Err("weak role key");
        }
        Ok(Self { root, key })
    }

    /// Admit a role-bound request at ingress, before performing protected work.
    /// The receiver checks the IC caller, its own identity and IC time locally.
    /// # Errors
    /// Refuses a mismatch, malformed signature or proof outside its validity window.
    pub fn require_role(
        &self,
        canister_types: &[&str],
        (claim, signature): &Proof,
    ) -> Result<(), &'static str> {
        use ic_platform_runtime::system;
        if claim.root != self.root
            || claim.subject != system::caller()
            || claim.receiver != system::canister_self()
            || !canister_types.contains(&claim.canister_type.as_str())
        {
            return Err("role refused");
        }
        claim.check_time()?;
        let signature = ic_platform::ed25519::Signature::from_slice(signature.as_slice())
            .map_err(|_| "signature")?;
        self.key
            .verify_strict(&claim.signing_bytes().map_err(|_| "claim")?, &signature)
            .map_err(|_| "signature")
    }
}

mod client;
pub mod trust;
pub use client::{Attested, RoleCallError, RoleCalls, RoleMethod};

#[cfg(feature = "role-verification")]
thread_local! {
    static TRUST: std::cell::OnceCell<RoleVerifier> = const { std::cell::OnceCell::new() };
}

#[cfg(feature = "role-verification")]
impl RoleVerifier {
    /// Attach this receiver's reopened pin to its role-protected endpoints.
    /// # Errors
    /// Refuses replacement during the current installation or upgrade.
    pub fn attach(self) -> Result<(), &'static str> {
        TRUST.with(|slot| slot.set(self).map_err(|_| "role verifier already attached"))
    }
}

/// Admission for the original role-bound call. The install pin and signed role are
/// immutable during a call; its time window can expire while the handler awaits.
#[cfg(feature = "role-verification")]
pub struct RoleAdmission<'a> {
    claim: &'a Claim,
    remote: Option<(u64, u64, u64)>,
}

#[cfg(feature = "role-verification")]
impl RoleAdmission<'_> {
    /// Check the admitted proof immediately before resuming protected work.
    /// # Errors
    /// Refuses outside the original proof's validity window.
    pub fn reauthorize(&self) -> Result<(), &'static str> {
        self.claim.check_time()?;
        if let Some((deadline, policy, membership)) = self.remote {
            if ic_platform_runtime::system::time() >= deadline {
                return Err("role trust expired");
            }
            trust::cached(self.claim.root, |entry| {
                if entry.policy_revision != policy
                    || entry.membership_revision != membership
                    || !entry.caller_types.contains(&self.claim.canister_type)
                {
                    return Err("role trust changed");
                }
                Ok(())
            })?;
        }
        Ok(())
    }
}

#[cfg(feature = "role-verification")]
pub(crate) fn verify_canister_types<'a>(
    canister_types: &[&str],
    proof: &'a Proof,
) -> Result<RoleAdmission<'a>, &'static str> {
    TRUST.with(|slot| {
        let local = slot.get().ok_or("missing role verifier")?;
        let claim = &proof.0;
        let remote = if claim.root == local.root {
            local.require_role(canister_types, proof)?;
            None
        } else {
            Some(trust::cached(claim.root, |entry| {
                if !entry.caller_types.contains(&claim.canister_type) {
                    return Err("role refused");
                }
                RoleVerifier::new(claim.root, &entry.key)?.require_role(canister_types, proof)?;
                Ok((
                    entry.expires_at_ns,
                    entry.policy_revision,
                    entry.membership_revision,
                ))
            })?)
        };
        Ok(RoleAdmission { claim, remote })
    })
}
