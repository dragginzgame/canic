//! A ready registry instance can acquire its own child under one immutable grant.
use super::super::{Artifact, State};
use super::{STATE, api, create, delivery, payment, placement};
use canic::sharding::{Allocation, Placement};
use canic_management_protocol::application::Arguments;
use canic_management_protocol::{Phase, Refusal, children::ChildId, stored};
use ic_platform_types::Principal;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize)]
pub(super) struct Registry {
    pub(super) grant: stored::SingletonGrant,
    // Original parent allocation generation maps to its child's custody and generation.
    pub(super) children: BTreeMap<[u8; 32], (ChildId, [u8; 32])>,
}

impl super::Pools {
    pub(super) fn project(&self, caller: Principal) -> Option<(usize, &super::ProjectClaim)> {
        let caller = caller.to_text();
        self.projects
            .iter()
            .enumerate()
            .find(|(_, claim)| claim.principal.as_ref() == Some(&caller))
    }

    pub(in crate::engine) fn singleton_owns(&self, binding: &canic::topology::Install) -> bool {
        self.singleton
            .as_ref()
            .is_some_and(|r| r.grant.canister_type == binding.canister_type)
            && self.project(binding.parent).is_some()
    }
}

pub(super) fn arguments(
    grant: &stored::SingletonGrant,
    parent: Principal,
) -> Result<Arguments, Refusal> {
    let binding = canic::topology::Install {
        root: api::canister_self(),
        parent,
        canister_type: grant.canister_type.clone(),
        application: grant.application.as_slice().to_vec(),
    };
    let bytes = binding.encode().map_err(|_| Refusal::Binding)?;
    let bytes = match &grant.receiver {
        None => bytes,
        #[cfg(feature = "auth")]
        Some(template) => {
            let mut receiver = canic::auth::install::Install::decode(template.as_slice())
                .map_err(|_| Refusal::Binding)?;
            if receiver.root != binding.root || !receiver.application.is_empty() {
                return Err(Refusal::Binding);
            }
            receiver.application = bytes;
            receiver.encode().map_err(|_| Refusal::Binding)?
        }
        #[cfg(not(feature = "auth"))]
        Some(_) => return Err(Refusal::Binding),
    };
    Arguments::new(bytes).map_err(|_| Refusal::Binding)
}

/// Approve an exact release and payer for one child per registry instance.
/// # Errors
/// Rejects a conflicting approval, unknown registry or invalid limits.
/// # Panics
/// Requires Root controller authority.
pub fn configure_singleton(grant: stored::SingletonGrant) -> Result<(), Refusal> {
    assert!(api::is_controller(&api::caller()), "controller required");
    super::admit_pool_change(false)?;
    STATE.with_borrow_mut(|cell| {
        let state = cell.as_mut().expect("open Root");
        let pools = &mut state.pools;
        if let Some(r) = &pools.singleton {
            return if r.grant == grant {
                Ok(())
            } else {
                Err(Refusal::Occupied)
            };
        }
        let registry = pools.instances.as_ref().ok_or(Refusal::Binding)?;
        if registry.hub != grant.registry
            || registry.reference.store != grant.reference.store
            || grant.creation_budget > canic_management_protocol::MAX_CREATION_BUDGET
            || grant.maximum == 0
            || pools
                .capacity
                .as_ref()
                .is_none_or(|c| grant.maximum > c.max_children)
            || grant.canister_type.is_empty()
            || grant.canister_type.len() > 64
        {
            return Err(Refusal::Binding);
        }
        if api::time() >= grant.expires_at_ns {
            return Err(Refusal::Time);
        }
        if state.artifact.rows().values().any(|artifact| {
            let Artifact::Application(_, lifecycle) = artifact else {
                return false;
            };
            canic::topology::Install::approved(lifecycle.creation.as_slice())
                .ok()
                .flatten()
                .is_some_and(|binding| {
                    binding.canister_type == grant.canister_type
                        && pools.project(binding.parent).is_some()
                })
        }) {
            return Err(Refusal::Occupied);
        }
        arguments(
            &grant,
            Principal::from_text(&grant.registry).map_err(|_| Refusal::Binding)?,
        )?;
        delivery::admit(&grant.reference, &grant.reference.manifest.hash)?;
        state.pool.put(&super::Key::Singleton, &grant);
        pools.singleton = Some(Registry {
            grant,
            children: BTreeMap::new(),
        });

        Ok(())
    })
}

pub(super) fn request(canister_type: &str, paid: Option<payment::Settlement>) -> Placement {
    let caller = api::caller();
    let selected = STATE.with_borrow(|cell| {
        let state = cell.as_ref().unwrap();
        let pools = &state.pools;
        let r = pools
            .singleton
            .as_ref()
            .filter(|r| r.grant.canister_type == canister_type)
            .ok_or(Placement::GrowthRefused)?;
        let (index, parent) = pools.project(caller).ok_or(Placement::GrowthRefused)?;
        let parent_slot = ChildId::INSTANCES[index];
        let parent_journal = &state.journal.rows()[&parent_slot].0;
        if parent_journal.phase != Phase::Ready
            || parent_journal.worker != parent.principal
            || state.artifact.rows()[&parent_slot]
                .sources()
                .map(|s| s.creation.operation)
                != Some(parent.generation)
        {
            return Err(Placement::GrowthRefused);
        }
        if let Some(&(slot, generation)) = r.children.get(&parent.generation) {
            let journal = &state.journal.rows()[&slot].0;
            return Err(placement::resolve(
                Allocation {
                    slot: slot.index() as u32,
                    generation,
                },
                journal.worker.as_deref(),
                state.artifact.rows()[&slot]
                    .sources()
                    .map(|s| s.creation.operation),
                journal,
            ));
        }
        if r.children.len() >= r.grant.maximum as usize {
            return Err(Placement::Full);
        }
        if api::time() >= r.grant.expires_at_ns {
            return Err(Placement::GrowthRefused);
        }
        let slot = ChildId::service(state.service_count()).ok_or(Placement::Full)?;
        let origin = paid.ok_or(Placement::GrowthRefused)?.origin();
        Ok((r.grant.clone(), slot, parent.generation, origin))
    });
    let (grant, slot, parent, origin) = match selected {
        Ok(v) => v,
        Err(outcome) => return outcome,
    };
    let Ok(args) = arguments(&grant, caller) else {
        return Placement::GrowthRefused;
    };
    let Some(generation) = create(
        origin,
        slot,
        grant.reference,
        args,
        api::time(),
        grant.expires_at_ns,
    ) else {
        return Placement::GrowthRefused;
    };
    STATE.with_borrow_mut(|cell| {
        let state = cell.as_mut().unwrap();
        super::retain_permanent(state, slot);
        assert!(
            state
                .pools
                .singleton
                .as_mut()
                .unwrap()
                .children
                .insert(parent, (slot, generation))
                .is_none()
        );
        state
            .pool
            .put(&super::Key::SingletonChild(parent), &(slot, generation));
    });
    Placement::Pending(Allocation {
        slot: slot.index() as u32,
        generation,
    })
}

pub(super) fn validate(state: &State) {
    let Some(r) = &state.pools.singleton else {
        return;
    };
    assert_eq!(
        r.grant.registry,
        state.pools.instances.as_ref().expect("registry grant").hub
    );
    assert!(r.children.len() <= r.grant.maximum as usize);
    let mut slots = std::collections::BTreeSet::new();
    for (parent, &(slot, generation)) in &r.children {
        let id = state
            .pools
            .projects
            .iter()
            .find(|p| p.generation == *parent)
            .and_then(|p| p.principal.as_deref())
            .expect("installed project");
        assert!(slots.insert(slot) && state.pools.permanent.contains(&slot));
        let artifact = &state.artifact.rows()[&slot];
        let source = &artifact.sources().expect("singleton release").creation;
        assert_eq!(source.operation, generation);
        assert_eq!(source.reference, r.grant.reference);
        let Artifact::Application(_, lifecycle) = artifact else {
            panic!("singleton install arguments")
        };
        assert_eq!(
            lifecycle.creation,
            arguments(&r.grant, Principal::from_text(id).unwrap()).unwrap()
        );
    }
}
