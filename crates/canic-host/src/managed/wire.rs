//! One selector for signed child methods and their retained response contracts.
use crate::{Plan, Result, network::principal, signed::Call};
use canic_management_protocol as protocol;

#[derive(Clone, Copy)]
pub(super) enum Method {
    Stage,
    Observe,
    Reconcile,
    StageUpgrade,
    ReconcileUpgrade,
}
type Encoder = fn(&Plan, &crate::ManagedOwner, canic::method::Frame) -> Result<Vec<u8>>;

impl Method {
    pub(super) fn id(self, plan: &Plan) -> u64 {
        self.contract(plan).1
    }

    pub(super) fn decode_status_reply<T: serde::de::DeserializeOwned>(
        self,
        plan: &Plan,
        bytes: &[u8],
    ) -> Result<T> {
        canic::method::decode_frame(
            bytes,
            canic::method::Frame {
                method: self.id(plan),
                direction: ic_wire::Direction::Response,
            },
            protocol::LIMITS,
        )
        .map_err(crate::supplier)
    }

    fn contract(self, plan: &Plan) -> (&'static str, u64, Encoder) {
        use super::stored;
        if plan
            .management()
            .is_some_and(|owner| owner.child_evidence_only)
            && matches!(self, Self::Observe)
        {
            return (
                "observe_child_deployments",
                protocol::application::CHILD_EVIDENCE,
                stored::observe,
            );
        }
        use canic::method::Contract as _;
        use protocol::application;
        match self {
            Self::Stage
                if plan
                    .management()
                    .is_some_and(|o| o.service_cycles.is_some()) =>
            {
                (
                    application::StageFundedService::NAME,
                    application::StageFundedService::ID,
                    stored::funded,
                )
            }
            Self::Stage
                if plan
                    .management()
                    .is_some_and(|m| m.reserved_child.is_some()) =>
            {
                (
                    "stage_reserved_child",
                    application::STAGE_RESERVED,
                    stored::reserved,
                )
            }
            Self::Stage => (
                "stage_child_creation",
                application::STAGE_CHILD_CREATION,
                stored::encode_creation,
            ),
            Self::Reconcile => (
                "reconcile_child_creation",
                application::RECONCILE_CHILD_CREATION,
                stored::encode_creation,
            ),
            Self::StageUpgrade => (
                "stage_child_upgrade",
                application::STAGE_CHILD_UPGRADE,
                stored::replacement,
            ),
            Self::ReconcileUpgrade => (
                "reconcile_child_upgrade",
                application::RECONCILE_CHILD_UPGRADE,
                stored::replacement,
            ),
            Self::Observe => (
                "observe_root_custody",
                application::CUSTODY,
                stored::observe,
            ),
        }
    }

    pub(super) fn call(self, plan: &Plan) -> Result<Call<'static>> {
        let owner = plan
            .management()
            .ok_or_else(|| crate::Error::Invalid("missing child scope".into()))?;
        let root = principal(&owner.root)?;
        let (method, id, encode) = self.contract(plan);
        let args = encode(
            plan,
            owner,
            canic::method::Frame {
                method: id,
                direction: ic_wire::Direction::Request,
            },
        )?;
        Ok(Call {
            canister: root,
            effective: root,
            method,
            args,
        })
    }
}

pub(crate) fn observation(plan: &Plan) -> Result<Call<'static>> {
    match plan.action {
        crate::PlanAction::UpgradeChild { .. } | crate::PlanAction::CreateChild(_) => {
            Method::Observe.call(plan)
        }
        _ => Err(crate::Error::Invalid(
            "expected Root-owned child observation".into(),
        )),
    }
}
