//! Connect a reviewed creation grant to the installation that first reached readiness.
use super::{Pools, STATE, api, singleton, stored};
use canic::auth::{
    enrollment::{Error, Grant, Pool},
    install::Install,
};
use canic_management_protocol::{
    application::Arguments, children::ChildId, stored::ChildCreationGrant as Branch,
};
use ic_platform_types::Principal;

fn digest(branch: &Branch) -> [u8; 32] {
    let bytes = ic_wire::evolution::encode_closed_core(
        branch,
        ic_wire::Encoding::Frame {
            method: stored::APPROVE_CHILD_CREATION,
            direction: ic_wire::Direction::Request,
        },
        stored::LIMITS,
    )
    .expect("retained creation approval");
    canic_management_protocol::digest(&bytes)
}
fn matches_install(g: &Grant<Pool>, args: Option<&Arguments>) -> bool {
    args.and_then(|a| Install::decode(a.as_slice()).ok())
        .is_some_and(|i| {
            i.pool_enrollment
                && i.root == g.receiver.root
                && i.issuer == g.issuer
                && i.role == g.grant.target.as_str()
                && i.network == g.audience.canonical_network_id
                && i.audience == g.audience.application_id
        })
}
pub(in crate::engine) fn check_receiver_pool(grant: &Grant<Pool>) -> Result<(), Error> {
    STATE.with_borrow(|s| {
        let pools = &s.as_ref().expect("open Root").pools;
        let matches = |b: Branch| {
            let args = match &b {
                Branch::Shared(g) => Some(&g.arguments),
                Branch::Dedicated(g) => Some(&g.arguments),
                Branch::Worker(_) => None,
                Branch::PerParent(g) => g.receiver.as_ref(),
            };
            matches_install(grant, args) && digest(&b) == grant.receiver.placement
        };
        (pools
            .shards
            .values()
            .any(|l| matches(Branch::Shared(l.approval.clone())))
            || pools
                .instances
                .as_ref()
                .is_some_and(|g| matches(Branch::Dedicated(g.clone())))
            || pools
                .singleton
                .as_ref()
                .is_some_and(|r| matches(Branch::PerParent(r.grant.clone()))))
        .then_some(())
        .ok_or(Error::Binding)
    })
}

impl Pools {
    fn verified_branch(
        &self,
        slot: ChildId,
        generation: [u8; 32],
        worker: &str,
        args: &Arguments,
    ) -> Option<Branch> {
        if let Some(ledger) = self.shard_at(slot) {
            let index = super::shard_index(slot);
            if ledger.generations[index] == Some(generation)
                && ledger.principals[index].as_deref() == Some(worker)
                && ledger.approval.arguments == *args
            {
                return Some(Branch::Shared(ledger.approval.clone()));
            }
        }
        if let Some(i) = ChildId::INSTANCES.iter().position(|s| *s == slot)
            && let Some(claim) = self.projects.get(i)
        {
            let pool = self.instances.as_ref()?;
            if claim.generation == generation
                && claim.principal.as_deref() == Some(worker)
                && pool.arguments == *args
            {
                return Some(Branch::Dedicated(pool.clone()));
            }
        }
        let registry = self.singleton.as_ref()?;
        let binding = canic::topology::Install::approved(args.as_slice()).ok()??;
        let (_, parent) = self.project(binding.parent)?;
        (registry.children.get(&parent.generation) == Some(&(slot, generation))
            && singleton::arguments(&registry.grant, binding.parent)
                .ok()
                .as_ref()
                == Some(args))
        .then(|| Branch::PerParent(registry.grant.clone()))
    }
}

pub(in crate::engine) fn enroll_verified(slot: ChildId, worker: &str) {
    let Some((branch, generation)) = STATE.with_borrow(|s| {
        let state = s.as_ref().expect("open Root");
        let crate::storage::Artifact::Application(sources, app) =
            state.artifact.rows().get(&slot)?
        else {
            return None;
        };
        let generation = sources.creation.operation;
        let branch = state
            .pools
            .verified_branch(slot, generation, worker, &app.creation)?;
        let reference = match &branch {
            Branch::Shared(g) => &g.reference,
            Branch::Dedicated(g) | Branch::Worker(g) => &g.reference,
            Branch::PerParent(g) => &g.reference,
        };
        (reference == &sources.creation.reference).then_some((branch, generation))
    }) else {
        return;
    };
    let receiver = Principal::from_text(worker).expect("installed principal");
    crate::engine::auth_grants::pool::bind(receiver, generation, digest(&branch), api::time());
}
