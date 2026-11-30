//! Conversion between mounted endpoint inputs and stable issuer intents.
use super::{Issue, Logout, Lookup, Refusal, Renew, Revoked, Status};
use ic_auth::issuer_memory::{
    IssueRequest, IssuedProof, IssuerAuthority, IssuerError, IssuerPolicy, IssuerStatus,
    IssuerTicket, MemoryIssuer, RenewRequest,
};
use ic_auth_protocol_types::{DelegatedRoleGrant, Principal};
use ic_auth_wire::wire as auth_wire;

impl From<IssuerError> for Refusal {
    fn from(error: IssuerError) -> Self {
        match error {
            IssuerError::Invalid => Refusal::Invalid,
            IssuerError::Denied => Refusal::Denied,
            IssuerError::Conflict | IssuerError::EpochClosed => Refusal::Conflict,
            IssuerError::Expired => Refusal::Expired,
            IssuerError::Capacity => Refusal::Capacity,
            IssuerError::Throttled => Refusal::Throttled,
            IssuerError::Pending
            | IssuerError::Dispatched
            | IssuerError::Clock
            | IssuerError::Closed => Refusal::Unavailable,
        }
    }
}

fn grants(
    input: auth_wire::List<crate::auth::protocol::model::DelegatedRoleGrant, 16>,
) -> Result<Vec<DelegatedRoleGrant>, Refusal> {
    input
        .into_vec()
        .into_iter()
        .map(|g| {
            Ok(DelegatedRoleGrant {
                target: g.target.as_str().parse().map_err(|_| Refusal::Invalid)?,
                scopes: g
                    .scopes
                    .as_slice()
                    .iter()
                    .map(|s| s.as_str().parse().map_err(|_| Refusal::Invalid))
                    .collect::<Result<_, _>>()?,
            })
        })
        .collect()
}

impl TryFrom<Issue> for IssueRequest {
    type Error = Refusal;
    fn try_from(input: Issue) -> Result<Self, Refusal> {
        Ok(Self {
            epoch: input.epoch,
            operation_id: input.operation_id,
            login_epoch: input.login_epoch,
            login_id: input.login_id,
            browser_public_key: input.browser_public_key,
            grants: grants(input.grants)?,
        })
    }
}

impl TryFrom<Renew> for RenewRequest {
    type Error = Refusal;
    fn try_from(input: Renew) -> Result<Self, Refusal> {
        Ok(RenewRequest {
            account: input.account,
            login_epoch: input.login_epoch,
            login_id: input.login_id,
            sequence: input.sequence,
            grants: grants(input.grants)?,
        })
    }
}

/// Check a signing response against the original dispatched claims and current
/// public authority before recording it. The callback checks current application
/// permission against the original account and grants. Auth checks the ticket, deadline, key
/// generation and restart fence before accepting a completion.
///
/// # Errors
/// Refuses an invalid signature, a different key or a stale signing ticket.
pub fn complete_ed25519(
    engine: &mut ic_auth::issuer_memory::MemoryIssuer,
    input: &ic_auth::issuer_memory::SigningInput,
    authority: ic_auth::issuer_memory::IssuerAuthority,
    public_key: [u8; 32],
    signature: [u8; 64],
    now_ns: u64,
    permit: impl FnOnce(Principal, &[DelegatedRoleGrant]) -> Result<(), Refusal>,
) -> Result<(), Refusal> {
    let intent = engine.intent(input.ticket())?;
    permit(intent.ticket.account(), intent.grants)?;
    verify_signature(
        input.claims(),
        authority.key_binding_id,
        public_key,
        signature,
    )?;
    engine.complete(input.ticket(), authority, signature, now_ns)?;
    Ok(())
}

fn verify_signature(
    claims: &[u8],
    expected_binding: [u8; 32],
    public_key: [u8; 32],
    signature: [u8; 64],
) -> Result<(), Refusal> {
    use ic_platform::ed25519::{Scalar, Signature, VerifyingKey};
    use sha2::{Digest, Sha256};

    let binding: [u8; 32] = Sha256::digest(public_key).into();
    let key = VerifyingKey::from_bytes(&public_key).map_err(|_| Refusal::Denied)?;
    let proof = Signature::from_bytes(&signature);
    if key.is_weak()
        || binding != expected_binding
        || !bool::from(Scalar::from_canonical_bytes(*proof.s_bytes()).is_some())
    {
        return Err(Refusal::Denied);
    }
    key.verify_strict(&Sha256::digest(claims), &proof)
        .map_err(|_| Refusal::Denied)
}

/// Outcome of admitting an issuer request. Only a fresh ticket may start signing.
pub enum Preparation {
    /// Reserve the effect before awaiting entropy or a signer.
    Fresh(IssuerTicket),
    /// Return the original status without dispatching another effect.
    Retained(Box<Status>),
}

impl Status {
    /// Project a retained Ed25519 result under its original admission deadline.
    /// Missing or incomplete operations are unresolved.
    ///
    /// # Errors
    /// Refuses a different proof mechanism or a result outside the endpoint budget.
    pub fn from_ed25519(value: Option<IssuerStatus<'_>>) -> Result<Self, Refusal> {
        let Some(IssuerStatus::Completed(result)) = value else {
            return Ok(Self::Unresolved);
        };
        let IssuedProof::Ed25519(signature) = result.proof else {
            return Err(Refusal::Unavailable);
        };
        Ok(Self::Issued {
            credential: crate::auth::protocol::model::PortableCredential {
                claims: auth_wire::Bytes::new(result.claims.to_vec())
                    .map_err(|_| Refusal::Capacity)?,
                proof: crate::auth::protocol::model::PortableProof::Ed25519(
                    auth_wire::Bytes::new(signature.to_vec()).map_err(|_| Refusal::Capacity)?,
                ),
            },
            admission_deadline_ns: result.admission_deadline_ns,
        })
    }
}

fn preparation(
    engine: &MemoryIssuer,
    ticket: IssuerTicket,
    existing: bool,
) -> Result<Preparation, Refusal> {
    if existing {
        let status = Status::from_ed25519(engine.reconcile(
            ticket.account(),
            ticket.epoch(),
            ticket.operation_id(),
        )?)?;
        Ok(Preparation::Retained(Box::new(status)))
    } else {
        Ok(Preparation::Fresh(ticket))
    }
}

impl Issue {
    /// Check the authenticated account's requested grants and reserve the exact initial intent.
    ///
    /// # Errors
    /// Propagates application denial, invalid grants and stable issuer refusals.
    pub fn prepare(
        self,
        engine: &mut MemoryIssuer,
        caller: Principal,
        policy: IssuerPolicy,
        authority: IssuerAuthority,
        now: u64,
        permit: impl FnOnce(Principal, &[DelegatedRoleGrant]) -> Result<(), Refusal>,
    ) -> Result<Preparation, Refusal> {
        let request = IssueRequest::try_from(self)?;
        permit(caller, &request.grants)?;
        let existing = engine
            .reconcile(caller, request.epoch, request.operation_id)?
            .is_some();
        let ticket = engine.prepare_issue(caller, &request, policy, authority, now)?;
        preparation(engine, ticket, existing)
    }
}

impl Renew {
    /// Authenticate the browser against its retained login before consulting application policy.
    ///
    /// # Errors
    /// Refuses missing browser authority, changed grants and expired or conflicting requests.
    pub fn prepare(
        self,
        engine: &mut MemoryIssuer,
        caller: Principal,
        authority: IssuerAuthority,
        now: u64,
        permit: impl FnOnce(Principal, &[DelegatedRoleGrant]) -> Result<(), Refusal>,
    ) -> Result<Preparation, Refusal> {
        let request = RenewRequest::try_from(self)?;
        let selection = engine.preflight_renewal(caller, &request)?;
        permit(selection.account, &selection.request.grants)?;
        let existing = engine.reconcile_renewal(caller, &request)?.is_some();
        let ticket = engine.prepare_renewal(caller, &request, authority, now)?;
        preparation(engine, ticket, existing)
    }
}

impl Lookup {
    /// Read the account's original issue result or the authenticated browser's renewal.
    ///
    /// # Errors
    /// Propagates an unknown account or a refused browser/login binding.
    pub fn reconcile(
        self,
        engine: &MemoryIssuer,
        caller: Principal,
        known_account: impl FnOnce(Principal) -> bool,
    ) -> Result<Status, Refusal> {
        match self {
            Self::Issue {
                epoch,
                operation_id,
            } => {
                if !known_account(caller) {
                    return Err(Refusal::Denied);
                }
                Status::from_ed25519(engine.reconcile(caller, epoch, operation_id)?)
            }
            Self::Renew(request) => Status::from_ed25519(
                engine
                    .reconcile_renewal(caller, &RenewRequest::try_from(request)?)?
                    .map(|r| r.status),
            ),
        }
    }
}

impl Logout {
    /// Revoke the captured browser caller's original login.
    ///
    /// # Errors
    /// Propagates authority and clock refusals from the retained login.
    pub fn revoke(
        &self,
        engine: &mut MemoryIssuer,
        caller: Principal,
        now: u64,
    ) -> Result<Revoked, Refusal> {
        let login_deadline_ns =
            engine.revoke_browser(caller, self.account, self.login_epoch, self.login_id, now)?;
        Ok(Revoked { login_deadline_ns })
    }
}

/// Recheck the application's permission for the retained intent and record the
/// exact nonce and approval before releasing canonical claims to a signer.
/// Call once after entropy returns, using the current authority and time.
///
/// # Errors
/// Refuses an invalid nonce, a denied intent, a stale ticket or repeat dispatch.
pub fn prepare_signature(
    engine: &mut MemoryIssuer,
    ticket: IssuerTicket,
    authority: IssuerAuthority,
    nonce: [u8; 16],
    now: u64,
    authorize: impl FnOnce(ic_auth::issuer_memory::IssuerIntent<'_>) -> Result<[u8; 32], Refusal>,
) -> Result<ic_auth::issuer_memory::SigningInput, Refusal> {
    if nonce == [0; 16] {
        return Err(Refusal::Unavailable);
    }
    let commitment = authorize(engine.intent(ticket)?)?;
    engine.record_nonce(ticket, authority, nonce, now)?;
    engine.record_approval(ticket, authority, commitment, now)?;
    Ok(engine.dispatch(ticket, authority, now)?)
}

#[cfg(test)]
mod tests;
