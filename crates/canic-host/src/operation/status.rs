//! Typed local evidence. JSON is an output format, never an internal transport.
use crate::{Cancellation, FleetPlan, Plan, PublicationProgress, Receipt};
use canic_management_protocol::{Status, store_maintenance, stored, upgrade};
use serde::Serialize;
use std::collections::BTreeMap;

/// Evidence available locally for a single effect attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttemptState {
    /// Prepared authority has not been signed.
    AuthorityRetainedNotSigned,
    /// No retained request attempt.
    NotSubmitted,
    /// A rejection is retained.
    RejectionRetained,
    /// A reply is retained.
    ReplyRetained,
    /// The request was signed and its remote outcome is unknown.
    SignedAttemptRetainedOutcomeUnknown,
}

impl AttemptState {
    /// Stable spelling used in machine-readable reports.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AuthorityRetainedNotSigned => "authority_retained_not_signed",
            Self::NotSubmitted => "not_submitted",
            Self::RejectionRetained => "rejection_retained",
            Self::ReplyRetained => "reply_retained",
            Self::SignedAttemptRetainedOutcomeUnknown => "signed_attempt_retained_outcome_unknown",
        }
    }
}

/// Local evidence for one retained approval; not a live observation.
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum OperationStatus {
    /// A whole-fleet approval and its independently retained steps.
    Fleet(Box<FleetStatus>),
    /// One deployment, maintenance or publication approval.
    Canister(Box<CanisterStatus>),
}

/// Retained evidence for a single approval.
#[derive(Debug, Serialize)]
pub struct CanisterStatus {
    /// Exact approval digest.
    pub operation: String,
    /// Validated original plan.
    pub plan: Plan,
    /// Local request custody; a reply alone does not prove success.
    pub effects: BTreeMap<String, AttemptState>,
    /// Historical deployment completion, when retained.
    pub receipt: Option<Receipt>,
    /// Authenticated child progress, when retained.
    pub management: Option<ManagementStatus>,
    /// Operation-specific evidence, preserving the existing JSON fields.
    #[serde(flatten)]
    pub detail: StatusDetail,
}

impl CanisterStatus {
    pub(crate) fn from_effects(
        operation: String,
        plan: &Plan,
        effects: BTreeMap<String, AttemptState>,
        detail: StatusDetail,
    ) -> Self {
        Self {
            operation,
            plan: plan.clone(),
            effects,
            detail,
            receipt: None,
            management: None,
        }
    }
}

/// Child creation and upgrade have different evidence contracts.
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum ManagementStatus {
    /// Retained creation evidence.
    Creation(Status),
    /// Retained upgrade evidence.
    Upgrade(upgrade::Status),
}

/// Additional evidence owned by artifact delivery, publication or Store maintenance.
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum StatusDetail {
    /// An application's original reply; the app owns its interpretation.
    Call {
        /// Retained reply, if observed.
        call: Option<crate::application::Reply>,
    },
    /// Exact historical Auth reply; no readiness or enrollment claim.
    Auth {
        /// Validated original response, if retained.
        auth: Option<crate::AuthReceipt>,
    },
    /// Removal has no deployment receipt.
    Removal {
        /// Exact successful response, if retained.
        removal: Option<crate::RemovalReceipt>,
    },
    /// Deployment has no additional fields.
    Deployment {},
    /// Store-backed child delivery retained from authenticated Root observations.
    StoredChild {
        /// No observation means unknown, including after an admission-only reply.
        delivery: Option<Box<stored::Delivery>>,
        /// Optional managed upgrade hook progress from the same authenticated Root custody.
        #[serde(skip_serializing_if = "Option::is_none")]
        maintenance: Option<Box<canic_management_protocol::application::Maintenance>>,
    },
    /// Publication completion is distinct from deployment completion.
    Publication {
        /// Validated retained publication, or an unconfirmed outcome.
        publication: Option<Box<PublicationProgress>>,
    },
    /// Store maintenance retains its own exact attempt.
    StoreMaintenance {
        /// Authenticated progress, or no retained observation.
        store_maintenance: Option<Box<store_maintenance::Status>>,
    },
}

/// One named fleet step; absence never proves no remote effect.
#[derive(Debug, Serialize)]
pub struct FleetStepStatus {
    /// Application definition name.
    pub name: String,
    /// Materialized step evidence, if present.
    pub state: Option<CanisterStatus>,
}

/// Application step and its separate artifact publication.
#[derive(Debug, Serialize)]
pub struct FleetChildStatus {
    /// Application definition name.
    pub name: String,
    /// Materialized deployment evidence, if present.
    pub state: Option<CanisterStatus>,
    /// Materialized publication evidence, if present.
    pub publication: Option<CanisterStatus>,
}

/// Whole-fleet evidence under the original approval.
#[derive(Debug, Serialize)]
pub struct FleetStatus {
    /// Exact fleet approval digest.
    pub operation: String,
    /// Validated original fleet plan.
    pub fleet_plan: FleetPlan,
    /// Independently operator-controlled Coordinator step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coordinator: Option<CanisterStatus>,
    /// Root step evidence.
    pub root: CanisterStatus,
    /// Retained revocation before effect preparation, if present.
    pub cancellation: Option<Cancellation>,
    /// Wasm Store step, outside application slots.
    pub store: FleetStepStatus,
    /// Application steps in permanent slot order.
    pub children: Vec<FleetChildStatus>,
}
