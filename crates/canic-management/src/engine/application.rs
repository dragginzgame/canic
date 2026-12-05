//! Application arguments share the existing creation journal, artifact lease and timers.
use super::{Artifact, STATE, delivery, snapshot};
use canic::topology::directory::ServiceInstall;
use canic_management_protocol::{
    Approval, Refusal, Status, application, children::ChildId, stored,
};
use ic_platform_runtime::system as api;

pub(super) fn verify_issuer_key(
    bindings: &canic::topology::directory::DbService,
) -> Result<(), Refusal> {
    #[cfg(feature = "role-issuer")]
    let trusted = super::role_issuer::retained_public()
        .is_some_and(|pin| pin.as_slice() == bindings.issuer_key);
    #[cfg(not(feature = "role-issuer"))]
    let trusted = {
        let _ = bindings;
        false
    };
    if !trusted {
        return Err(Refusal::Binding);
    }
    Ok(())
}

pub(super) fn with_lifecycle<T>(
    slot: ChildId,
    read: impl FnOnce(&application::Lifecycle) -> T,
) -> Option<T> {
    STATE.with_borrow(|state| {
        let artifact = state
            .as_ref()
            .expect("open engine")
            .artifact
            .rows()
            .get(&slot)?;
        match artifact {
            Artifact::Application(_, value) => Some(read(value)),
            _ => None,
        }
    })
}

pub(super) fn lifecycle(slot: ChildId) -> Option<application::Lifecycle> {
    with_lifecycle(slot, Clone::clone)
}

pub(super) fn uses_upgrade_hooks(slot: ChildId) -> bool {
    with_lifecycle(slot, |l| l.upgrade_hooks).unwrap_or(false)
}

pub(super) fn arguments(slot: ChildId, upgrade: bool) -> Vec<u8> {
    lifecycle(slot).map_or_else(Vec::new, |value| {
        if upgrade && !value.upgrade_hooks {
            Vec::new()
        } else if upgrade {
            value
                .upgrades
                .last()
                .expect("retained upgrade arguments")
                .arguments
                .as_slice()
                .to_vec()
        } else {
            let bytes = value.creation.into_vec();
            #[cfg(feature = "sharding")]
            if let Some(generation) = super::sharding::worker_generation(slot)
                && let Ok(mut install) = canic::topology::Install::decode(&bytes)
                && (install.application == canic::topology::WORKER_GENERATION
                    || canic::topology::worker::minimum_reuse_cycles(&install.application)
                        .is_some())
            {
                install.application = generation.to_vec();
                return install.encode().expect("approved worker generation");
            }
            bytes
        }
    })
}

pub(super) fn require_legacy() {
    #[cfg(feature = "role-issuer")]
    super::role_issuer::require_unprepared();
    assert!(
        super::service_slots()
            .into_iter()
            .all(|slot| lifecycle(slot).is_none()),
        "application custody required"
    );
}

/// Retain exact initialization bytes under the existing Store creation authority.
/// # Errors
/// Refuses changed arguments, invalid authority or exhausted custody.
/// # Panics
/// Traps for noncontrollers or failed durable writes.
fn stage(
    slot: ChildId,
    target: Option<ic_platform_types::Principal>,
    input: application::Stage<Approval>,
) -> Result<Status, Refusal> {
    assert!(api::is_controller(&api::caller()), "controller required");
    if super::store_maintenance::active() {
        return Err(Refusal::Occupied);
    }
    if let Some(previous) = snapshot(slot).approval {
        return if previous == input.source.approval
            && lifecycle(slot).is_some_and(|l| {
                l.creation == input.arguments
                    && l.upgrade_hooks == input.source.reference.upgrade_hooks
            })
            && delivery::source(slot, false).is_some_and(|s| s.reference == input.source.reference)
        {
            Ok(super::status(slot))
        } else {
            Err(Refusal::Occupied)
        };
    }
    if !input.source.reference.upgrade_hooks && input.arguments.as_slice().is_empty() {
        return Err(Refusal::Binding);
    }
    if let Some(binding) = canic::topology::Install::approved(input.arguments.as_slice())
        .map_err(|_| Refusal::Binding)?
    {
        binding
            .check_root(api::canister_self())
            .map_err(|_| Refusal::Binding)?;
        // A declared parent receives authority over this child. Check Root's
        // own installation evidence before reserving capacity or cycles.
        #[cfg(feature = "sharding")]
        if STATE.with_borrow(|s| {
            s.as_ref()
                .expect("open engine")
                .pools
                .singleton_owns(&binding)
        }) {
            return Err(Refusal::Binding);
        }
        let parent = binding.parent.to_text();
        let owns_parent = STATE.with_borrow(|state| {
            state
                .as_ref()
                .expect("open engine")
                .journal
                .rows()
                .values()
                .any(|journal| {
                    journal.0.phase == canic_management_protocol::Phase::Ready
                        && journal.0.worker.as_ref() == Some(&parent)
                })
        });
        if !owns_parent {
            return Err(Refusal::Binding);
        }
    }
    if let Some(bindings) = canic::topology::directory::DbService::from_receiver(
        input.arguments.as_slice(),
        api::canister_self(),
    )
    .map_err(|_| Refusal::Binding)?
    {
        verify_issuer_key(&bindings)?;
    }
    if let Ok(named) = ServiceInstall::approved(input.arguments.as_slice(), api::canister_self()) {
        let mut count = 0;
        for other in super::service_slots()
            .into_iter()
            .filter_map(super::directory::named_service)
        {
            if other.name == named.name {
                return Err(Refusal::Binding);
            }
            count += 1;
        }
        if count >= canic::topology::directory::MAX_SERVICES {
            return Err(Refusal::Binding);
        }
    }
    input
        .source
        .approval
        .validate_service(&api::canister_self().to_text(), api::time())?;
    delivery::admit(&input.source.reference, &input.source.approval.module_hash)?;
    admit_creation(super::Origin::Permanent(target), slot, input)
}

/// Caller has already admitted the effect owner, source and exact nonempty bytes.
pub(super) fn admit_creation(
    origin: super::Origin,
    slot: ChildId,
    input: application::Stage<Approval>,
) -> Result<Status, Refusal> {
    let upgrade_hooks = input.source.reference.upgrade_hooks;
    let operation = input.pin(application::STAGE, slot).operation;
    let source = stored::Sources {
        creation: stored::Delivery {
            reference: input.source.reference,
            operation,
            state: stored::PinState::Pending,
            cache_deadline: None,
        },
        upgrades: vec![],
    };
    super::admit(
        origin,
        slot,
        input.source.approval,
        Artifact::Application(
            source,
            application::Lifecycle {
                upgrade_hooks,
                creation: input.arguments,
                upgrades: vec![],
            },
        ),
    )
}

/// Reconcile the original complete creation without renewing authority.
/// # Panics
/// Traps for noncontrollers or changed bindings.
async fn reconcile(slot: ChildId, input: application::Stage<Approval>) -> Status {
    assert!(api::is_controller(&api::caller()), "controller required");
    assert_eq!(
        lifecycle(slot).expect("application custody").upgrade_hooks,
        input.source.reference.upgrade_hooks
    );
    assert_eq!(
        lifecycle(slot).expect("application custody").creation,
        input.arguments
    );
    assert_eq!(
        delivery::source(slot, false)
            .expect("Store source")
            .reference,
        input.source.reference
    );
    super::reconcile_bound(slot, input.source.approval).await
}

/// Complete Root and application custody; this read never schedules effects.
/// # Panics
/// Traps if storage has not opened.
#[must_use]
pub fn custody(selected: Option<application::DeploymentSelector>) -> application::Custody {
    #[cfg(feature = "role-issuer")]
    super::role_issuer::require_unprepared();
    child_evidence(selected)
}

struct ChildEvidence<'a> {
    journal: &'a super::Journal,
    sources: Option<&'a stored::Sources>,
    lifecycle: Option<&'a application::Lifecycle>,
}

impl<'a> ChildEvidence<'a> {
    fn new(journal: &'a super::Journal, artifact: &'a Artifact) -> Self {
        Self {
            journal,
            sources: artifact.sources(),
            lifecycle: match artifact {
                Artifact::Application(_, lifecycle) => Some(lifecycle),
                _ => None,
            },
        }
    }

    fn upgrade_artifacts(
        &self,
        index: usize,
    ) -> (Option<&stored::Delivery>, Option<&application::Maintenance>) {
        (
            self.sources.and_then(|s| s.upgrades.get(index)),
            self.lifecycle.and_then(|l| l.upgrades.get(index)),
        )
    }

    fn selected(&self, request: &application::DeploymentSelector) -> application::ChildCustody {
        let pinned = request.value.as_ref().and_then(|approval| {
            self.journal
                .upgrade_history()
                .enumerate()
                .find(|(_, status)| status.approval.as_ref() == Some(approval))
        });
        let (status, source, maintenance) = if let Some((index, status)) = pinned {
            let (source, maintenance) = self.upgrade_artifacts(index);
            if self.sources.is_some() {
                assert!(source.is_some(), "retained upgrade source");
            }
            (Some(status.clone()), source.cloned(), maintenance.cloned())
        } else {
            (None, None, None)
        };
        application::ChildCustody {
            slot: request.slot,
            journal: canic_management_protocol::custody::Custody {
                creation: self.journal.0.clone(),
                upgrades: status.into_iter().collect(),
            },
            sources: self.sources.map(|s| stored::Sources {
                creation: s.creation.clone(),
                upgrades: source.into_iter().collect(),
            }),
            lifecycle: self.lifecycle.map(|l| application::Lifecycle {
                upgrade_hooks: l.upgrade_hooks,
                creation: l.creation.clone(),
                upgrades: maintenance.into_iter().collect(),
            }),
        }
    }
}

/// Observe child deployments. This endpoint grants no Root maintenance authority.
/// # Panics
/// Requires open Root storage.
#[must_use]
pub fn child_evidence(selected: Option<application::DeploymentSelector>) -> application::Custody {
    STATE.with_borrow(|state| {
        let state = state.as_ref().expect("open engine");
        if let Some(request) = selected {
            let slot = request.slot;
            assert!(slot.service_index().is_some(), "permanent service required");
            let child = if let Some(journal) = state.journal.rows().get(&slot) {
                ChildEvidence::new(journal, &state.artifact.rows()[&slot]).selected(&request)
            } else {
                application::ChildCustody {
                    slot,
                    journal: canic_management_protocol::custody::Custody {
                        creation: Status::default(),
                        upgrades: vec![],
                    },
                    sources: None,
                    lifecycle: None,
                }
            };
            return application::Custody {
                children: vec![child],
                store_operation: state.metadata.maintenance.clone(),
                store_history: vec![],
            };
        }
        let children = state
            .journal
            .rows()
            .iter()
            .filter(|(id, _)| id.service_index().is_some())
            .map(|(&slot, journal)| {
                let child = ChildEvidence::new(journal, &state.artifact.rows()[&slot]);
                application::ChildCustody {
                    slot,
                    journal: journal.custody(),
                    sources: child.sources.cloned(),
                    lifecycle: child.lifecycle.cloned(),
                }
            })
            .collect();
        application::Custody {
            children,
            store_operation: state.metadata.maintenance.clone(),
            store_history: state.metadata.history.clone(),
        }
    })
}

pub(super) fn upgrade_matches(slot: ChildId, input: &application::Upgrade) -> bool {
    STATE.with_borrow(|state| {
        let state = state.as_ref().expect("open engine");
        let journal = &state.journal.rows()[&slot];
        let Artifact::Application(sources, lifecycle) = &state.artifact.rows()[&slot] else {
            return false;
        };
        journal
            .2
            .iter()
            .chain(std::iter::once(&journal.1))
            .position(|s| s.approval.as_ref() == Some(&input.source.source.approval))
            .is_some_and(|i| {
                lifecycle.upgrades.get(i).is_some_and(|m| {
                    m.attempt == input.attempt && m.arguments == input.source.arguments
                }) && sources.upgrades.get(i).is_some_and(|s| {
                    s.reference == input.source.source.reference && s.pin() == input.pin(slot)
                })
            })
    })
}

/// Admit the supplier's exact maintenance attempt under the existing upgrade owner.
/// # Errors
/// Refuses incompatible application or changed authority.
/// # Panics
/// Traps for noncontrollers and failed durable writes.
fn stage_upgrade(
    slot: ChildId,
    input: application::Upgrade,
) -> Result<canic_management_protocol::upgrade::Status, Refusal> {
    super::upgrade::stage_input(slot, super::upgrade::Input::Application(input))
}

/// Reconcile under the original complete upgrade approval.
/// # Panics
/// Traps for unauthorized or mismatched input.
async fn reconcile_upgrade(
    slot: ChildId,
    input: application::Upgrade,
) -> canic_management_protocol::upgrade::Status {
    assert!(api::is_controller(&api::caller()), "controller required");
    assert!(
        upgrade_matches(slot, &input),
        "complete application upgrade binding"
    );
    super::upgrade::reconcile_bound(slot, input.source.source.approval).await
}

/// Stage the selected creation under its original custody owner.
/// # Errors
/// Staging refuses a changed or inadmissible operation.
/// # Panics
/// Requires an admitted controller and the configured custody owner.
pub fn stage_child_creation(
    slot: ChildId,
    input: application::Creation,
) -> Result<canic_management_protocol::Status, canic_management_protocol::Refusal> {
    let amount = match &input {
        application::Deployment::Stored(s) => s.approval.creation_cycles,
        application::Deployment::Application(s) => s.source.approval.creation_cycles,
    };
    if amount != canic_management_protocol::CREATION_CYCLES {
        return Err(Refusal::Binding);
    }
    match input {
        application::Deployment::Stored(value) => super::stored_api::stage(slot, None, value),
        application::Deployment::Application(value) => stage(slot, None, value),
    }
}

/// Reconcile the selected creation under its original custody owner.
/// # Panics
/// Requires an admitted controller and the configured custody owner.
pub async fn reconcile_child_creation(
    slot: ChildId,
    input: application::Creation,
) -> canic_management_protocol::Status {
    match input {
        application::Deployment::Stored(value) => super::stored_api::reconcile(slot, value).await,
        application::Deployment::Application(value) => reconcile(slot, value).await,
    }
}

/// Stage the selected replacement under its original custody owner.
/// # Errors
/// Staging refuses a changed or inadmissible operation.
/// # Panics
/// Requires an admitted controller and the configured custody owner.
pub fn stage_child_upgrade(
    slot: ChildId,
    input: application::Replacement,
) -> Result<canic_management_protocol::upgrade::Status, canic_management_protocol::Refusal> {
    match input {
        application::Deployment::Stored(value) => super::stored_api::stage_upgrade(slot, value),
        application::Deployment::Application(value) => stage_upgrade(slot, value),
    }
}

/// Reconcile the selected replacement under its original custody owner.
/// # Panics
/// Requires an admitted controller and the configured custody owner.
pub async fn reconcile_child_upgrade(
    slot: ChildId,
    input: application::Replacement,
) -> canic_management_protocol::upgrade::Status {
    match input {
        application::Deployment::Stored(value) => {
            super::stored_api::reconcile_upgrade(slot, value).await
        }
        application::Deployment::Application(value) => reconcile_upgrade(slot, value).await,
    }
}

/// Observe a bounded Root-maintenance page. The revision changes on custody writes and Root upgrade.
/// # Panics
/// Requires an opened Root with admitted maintenance custody.
#[must_use]
pub fn custody_page(key: application::CustodyKey) -> application::CustodyPage {
    use application::{CustodyItem as Item, CustodyKey as Key};
    #[cfg(feature = "role-issuer")]
    super::role_issuer::require_unprepared();
    STATE.with_borrow(|s| {
        let state = s.as_ref().expect("open Root");
        let item = (|| match key {
            Key::Inventory => {
                let children = state.service_count() as u64;
                let store_attempts = (state.metadata.history.len()
                    + usize::from(state.metadata.maintenance.is_some()))
                    as u64;
                Some(match state.metadata.coordinator {
                    Some(binding) => Item::CoordinatedInventory {
                        children,
                        store_attempts,
                        binding,
                    },
                    None => Item::Inventory {
                        children,
                        store_attempts,
                    },
                })
            }
            Key::Store(n) => {
                let i = usize::try_from(n).ok()?;
                let s = if i == state.metadata.history.len() {
                    state.metadata.maintenance.as_ref()
                } else {
                    state.metadata.history.get(i)
                }?;
                Some(Item::Store(Box::new(s.clone())))
            }
            Key::Child(slot) | Key::Upgrade(slot, _) => {
                slot.service_index()?;
                let journal = state.journal.rows().get(&slot)?;
                let child = ChildEvidence::new(journal, state.artifact.rows().get(&slot)?);
                if let Key::Upgrade(_, n) = key {
                    let index = usize::try_from(n).ok()?;
                    let status = journal.upgrade_at(index)?;
                    let (source, lifecycle) = child.upgrade_artifacts(index);
                    Some(Item::Upgrade {
                        status: Box::new(status.clone()),
                        source: source.cloned(),
                        lifecycle: lifecycle.cloned(),
                    })
                } else {
                    Some(Item::Child {
                        creation: journal.0.clone(),
                        source: child.sources.map(|s| s.creation.clone()),
                        upgrade_hooks: child.lifecycle.is_some_and(|l| l.upgrade_hooks),
                        arguments: child.lifecycle.map(|l| l.creation.clone()),
                        upgrades: journal.upgrade_history().count() as u64,
                    })
                }
            }
        })();
        application::CustodyPage {
            #[cfg(feature = "auth")]
            enrollment: (key == Key::Inventory)
                .then(|| super::auth_grants::commitment(&state.auth_history)),
            #[cfg(not(feature = "auth"))]
            enrollment: None,
            revision: (state.open_version, crate::storage::revision()),
            key,
            item,
        }
    })
}

/// Install only at the exact permanent principal reserved by the controller.
/// # Errors
/// Refuses changed targets and mismatched or expired creation approvals.
/// # Panics
/// Requires open Root state and controller authority.
#[cfg(feature = "sharding")]
pub fn stage_reserved_child(
    slot: ChildId,
    target: &str,
    input: application::Stage<Approval>,
) -> Result<Status, Refusal> {
    if input.source.approval.creation_cycles != canic_management_protocol::CREATION_CYCLES {
        return Err(Refusal::Binding);
    }
    reserved(slot, target, input)
}

/// Admit the distinct funded-service contract against the original permanent slot.
/// # Errors
/// Refuses invalid amounts, targets or installation authority.
/// # Panics
/// Requires an initialized Root and its controller.
#[cfg(feature = "sharding")]
pub fn stage_funded_service(
    slot: ChildId,
    target: Option<&str>,
    input: application::Stage<Approval>,
) -> Result<Status, Refusal> {
    if input.source.approval.creation_cycles <= canic_management_protocol::CREATION_CYCLES {
        return Err(Refusal::Binding);
    }
    if let Some(target) = target {
        return reserved(slot, target, input);
    }
    if !input.source.reference.upgrade_hooks && input.arguments.as_slice().is_empty() {
        super::stored_api::stage(slot, None, input.source)
    } else {
        stage(slot, None, input)
    }
}

#[cfg(feature = "sharding")]
fn reserved(
    slot: ChildId,
    target: &str,
    input: application::Stage<Approval>,
) -> Result<Status, Refusal> {
    let principal =
        ic_platform_types::Principal::from_text(target).map_err(|_| Refusal::Binding)?;
    if target != principal.to_text() {
        return Err(Refusal::Binding);
    }
    let assigned = STATE.with_borrow(|s| {
        let pools = &s.as_ref().expect("open Root").pools;
        if pools
            .reserved_service_cycles(slot)
            .is_some_and(|cycles| cycles != input.source.approval.creation_cycles)
        {
            return None;
        }
        pools
            .reserved_child(slot)
            .map(|(_, id)| id)
            .or_else(|| pools.standby_claim(slot))
    });
    if assigned != Some(principal) {
        return Err(Refusal::Binding);
    }
    if !input.source.reference.upgrade_hooks && input.arguments.as_slice().is_empty() {
        return super::stored_api::stage(slot, Some(principal), input.source);
    }
    stage(slot, Some(principal), input)
}
