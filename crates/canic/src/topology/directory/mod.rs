//! Local view of the published services in one managed fleet.

use ic_platform_types::Principal;
use serde::{Deserialize, Serialize};

#[cfg(test)]
mod tests;

pub(super) fn check_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty()
        || name.len() > 64
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err("invalid directory name");
    }
    Ok(())
}

/// Opt-in install arguments for a named service. The controller's ordinary application
/// approval retains these exact bytes; the principal is learned from Root's install result.
#[derive(Debug, Serialize, Deserialize)]
pub struct ServiceInstall {
    /// Principal explicitly authorized to administer this hub’s routes.
    pub hub_operator: Option<Principal>,
    /// Operator authorized to administer direct-child payments on this actor.
    pub funding_operator: Option<Principal>,
    /// Stable service name.
    pub name: String,
    /// Role used in local lookup.
    pub canister_type: String,
    /// Opaque inner arguments for the application.
    pub application: Vec<u8>,
}

impl ServiceInstall {
    const FRAME: ic_wire::Encoding = ic_wire::Encoding::Frame {
        method: ic_wire::method_id("canic.managed_service_install.v1"),
        direction: ic_wire::Direction::Request,
    };

    /// Read a named service from its direct install or from a DB receiver policy.
    /// # Errors
    /// Refuses malformed bindings and an enclosing Auth policy naming a different Root.
    pub fn approved(bytes: &[u8], root: Principal) -> Result<Self, &'static str> {
        #[cfg(feature = "auth")]
        if crate::auth::install::Install::is_frame(bytes) {
            let receiver = crate::auth::install::Install::decode(bytes)
                .map_err(|_| "malformed receiver installation")?;
            if receiver.root != root {
                return Err("conflicting service Root");
            }
            return Self::decode(&receiver.application);
        }
        let _ = root;
        Self::decode(bytes)
    }

    fn validate(&self) -> Result<(), &'static str> {
        check_name(&self.name)?;
        check_name(&self.canister_type)?;
        if [self.hub_operator, self.funding_operator]
            .into_iter()
            .flatten()
            .any(|p| p == Principal::anonymous() || p == Principal::management_canister())
        {
            return Err("invalid hub operator");
        }
        Ok(())
    }

    /// Encode the service declaration into an existing bounded install approval.
    /// # Errors
    /// Refuses invalid names or excessive arguments.
    pub fn encode(&self) -> Result<Vec<u8>, &'static str> {
        self.validate()?;
        crate::wire::encode(self, Self::FRAME, super::LIMITS).map_err(|_| "service install frame")
    }

    /// Decode and validate this service's method-bound install arguments.
    /// # Errors
    /// Refuses an unrelated frame, invalid names or excessive arguments.
    pub fn decode(bytes: &[u8]) -> Result<Self, &'static str> {
        let service: Self = crate::wire::decode(bytes, Self::FRAME, super::LIMITS)
            .map_err(|_| "service install frame")?;
        service.validate()?;
        Ok(service)
    }
}

/// A named service admitted for fleet-wide discovery.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "inspection", derive(ic_wire::WireSchema))]
pub struct Service {
    /// Stable service name within the fleet.
    pub name: String,
    /// Several services may share a canister type.
    pub canister_type: String,
    /// Current deployed identity.
    pub canister: Principal,
}

/// Maximum published service names shared by a fleet.
pub const MAX_SERVICES: usize = 256;

/// Complete service directory for one revision. Child allocation tables stay with their owners.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "inspection", derive(ic_wire::WireSchema))]
pub struct Directory {
    /// Monotonic publication revision, starting at one.
    pub revision: u64,
    /// Ordered by service name, independently of canister type or principal.
    pub services: Vec<Service>,
}

impl Directory {
    /// Check service identity, bounds and canonical row ordering before publication or receipt.
    /// # Errors
    /// Refuses invalid names, canister identities, ordering or revision.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.revision == 0 || self.services.len() > MAX_SERVICES {
            return Err("invalid directory revision or service count");
        }
        let mut principals = std::collections::BTreeSet::new();
        let mut preceding = None;
        for service in &self.services {
            check_name(&service.name)?;
            check_name(&service.canister_type)?;
            if preceding.is_some_and(|name| name >= service.name.as_str())
                || service.canister.as_slice().last() != Some(&1)
                || !principals.insert(service.canister)
            {
                return Err("invalid or duplicate service identity or order");
            }
            preceding = Some(service.name.as_str());
        }
        Ok(())
    }

    /// Resolve an exact published service name in this local revision.
    #[must_use]
    pub fn by_name(&self, name: &str) -> Option<Principal> {
        self.services
            .iter()
            .find(|service| service.name == name)
            .map(|service| service.canister)
    }

    /// Resolve a single service in this revision without selecting among siblings.
    /// # Errors
    /// Refuses a missing canister type or a canister type shared by multiple services.
    pub fn unique_by_type(&self, canister_type: &str) -> Result<Principal, &'static str> {
        let mut matches = self.by_type(canister_type);
        let principal = matches.next().ok_or("service type missing")?;
        if matches.next().is_some() {
            return Err("service type ambiguous");
        }
        Ok(principal)
    }

    /// Resolve every exact canister type match from this revision in service-name order.
    pub fn by_type<'a>(&'a self, canister_type: &'a str) -> impl Iterator<Item = Principal> + 'a {
        self.services
            .iter()
            .filter(move |service| service.canister_type == canister_type)
            .map(|service| service.canister)
    }
}

/// Failure to accept or acknowledge a local topology update
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "inspection", derive(ic_wire::WireSchema))]
pub enum DirectoryError {
    /// Unexpected topology sender.
    Unauthorized,
    /// Invalid topology delivery.
    InvalidDelivery,
    /// Installation generation changed.
    GenerationChanged,
    /// Directory revision conflicts with retained state.
    RevisionConflict,
    /// Child installation was withdrawn.
    Withdrawn,
    /// Directory storage budget exhausted.
    Capacity,
    /// Directory has not been opened.
    Unavailable,
    /// Child directory delivery unconfirmed.
    ChildUnconfirmed,
}

impl std::fmt::Display for DirectoryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unauthorized => "Unexpected topology sender",
            Self::InvalidDelivery => "Invalid topology delivery",
            Self::GenerationChanged => "Installation generation changed",
            Self::RevisionConflict => "Directory revision conflicts with retained state",
            Self::Withdrawn => "Child installation was withdrawn",
            Self::Capacity => "Directory storage budget exhausted",
            Self::Unavailable => "Directory has not been opened",
            Self::ChildUnconfirmed => "Child directory delivery unconfirmed",
        })
    }
}

impl std::error::Error for DirectoryError {}

/// One addressed installation on the remaining path, in parent-to-child order.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "inspection", derive(ic_wire::WireSchema))]
pub struct Hop {
    /// Approved shared-shard pool, absent for other placement kinds.
    pub shard_pool: Option<String>,
    /// Installed canister.
    pub canister: Principal,
    /// Approved canister type, including for unnamed children.
    pub canister_type: String,
    /// Root's immutable creation operation.
    pub generation: [u8; 32],
}

/// Root's advisory daily capture timing for one installation.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "inspection", derive(ic_wire::WireSchema))]
pub struct BackupTiming {
    /// Monotonic assignment revision, independent of directory changes.
    pub revision: u64,
    /// Planned interruption start in seconds since midnight UTC. Absent when inactive.
    pub daily_at_utc_secs: Option<u32>,
}

/// Parent-authenticated directory delivery. The first hop is its intended receiver.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "inspection", derive(ic_wire::WireSchema))]
pub struct Delivery {
    /// Shared services at the selected revision.
    pub directory: Directory,
    /// Assignment for the final hop only. Absence leaves its last assignment intact.
    pub backup_timing: Option<BackupTiming>,
    /// Exact branch remaining for this delivery.
    pub path: Vec<Hop>,
}

/// Root's outcome when replaying a retained directory revision to a named service.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "inspection", derive(ic_wire::WireSchema))]
pub enum RedeliveryError {
    /// Root has no ready named services.
    NoReadyServices,
    /// Retained services failed directory validation.
    InvalidDirectory,
    /// Root's directory changed before or during delivery.
    RevisionChanged,
    /// The requested service is absent from this revision.
    UnknownService,
    /// At least one path lacked a successful acknowledgement.
    DeliveryUnconfirmed,
}

/// Deliver a named service's original directory revision again.
pub struct RedeliverDirectoryRevision;

impl crate::method::Contract for RedeliverDirectoryRevision {
    const NAME: &'static str = "redeliver_directory_revision";
    const ID: u64 = ic_wire::method_id("canic.topology.redeliver_directory_revision.v1");
    type Input = (String, u64);
    type Output = Result<u64, RedeliveryError>;
}

/// Directional Wire contract for a full service directory delivery.
pub struct ReceiveDirectory;

impl crate::method::Contract for ReceiveDirectory {
    const NAME: &'static str = "canic_receive_directory";
    const ID: u64 = ic_wire::method_id("canic.topology.deliver_installation.v1");
    const REQUEST: ic_wire::Limits = DIRECTORY_LIMITS;
    const REPLY: ic_wire::Limits = crate::method::LIMITS;
    type Input = Delivery;
    type Output = Result<(), DirectoryError>;
}

/// Deliver the directory together with an independently versioned routing snapshot.
pub struct ReceiveRoutedDirectory;
impl crate::method::Contract for ReceiveRoutedDirectory {
    const NAME: &'static str = "canic_receive_routed_directory";
    const ID: u64 = ic_wire::method_id("canic.topology.deliver_routed_directory.v1");
    const REQUEST: ic_wire::Limits = ic_wire::Limits {
        bytes: 2 * DIRECTORY_LIMITS.bytes,
        nodes: 2 * DIRECTORY_LIMITS.nodes,
        allocation: 2 * DIRECTORY_LIMITS.allocation,
        depth: DIRECTORY_LIMITS.depth + 2,
    };
    type Input = (Delivery, super::routing::Roster);
    type Output = Result<(), DirectoryError>;
}

/// Query this installation's last published backup assignment.
pub struct ReadBackupTiming;

impl crate::method::Contract for ReadBackupTiming {
    const NAME: &'static str = "canic_backup_timing";
    const ID: u64 = ic_wire::method_id("canic.topology.backup_timing.v1");
    type Input = ();
    type Output = Option<BackupTiming>;
}

/// Withdraw one exact child installation before its principal can be recycled.
pub struct WithdrawChild;

impl crate::method::Contract for WithdrawChild {
    const NAME: &'static str = "canic_withdraw_child";
    const ID: u64 = ic_wire::method_id("canic.withdraw_child.v1");
    const REQUEST: ic_wire::Limits = DIRECTORY_LIMITS;
    type Input = (Principal, [u8; 32]);
    type Output = Result<(), DirectoryError>;
}

/// Mount delivery into the actor’s retained service directory. Install or reopen the
/// index during the actor's lifecycle before receiving the first publication.
#[cfg(feature = "storage")]
#[macro_export]
macro_rules! mount_service_directory {
    () => {
        #[$crate::__canic_query(contract = $crate::topology::routing::ReadCachedRoutingGroups)]
        fn read_routing_groups(known: Option<u64>) -> Option<$crate::topology::routing::Roster> {
            $crate::topology::directory::retained::DIRECTORY.with_borrow(|slot| {
                let roster = slot.as_ref()?.routing()?;
                (known != Some(roster.generation)).then(|| roster.clone())
            })
        }

        #[$crate::__canic_query(contract = $crate::topology::directory::ReadBackupTiming)]
        fn backup_timing((): ()) -> Option<$crate::topology::directory::BackupTiming> {
            $crate::topology::directory::retained::DIRECTORY
                .with_borrow(|index| index.as_ref()?.backup_timing())
        }

        #[$crate::__canic_update(contract = $crate::topology::directory::ReceiveDirectory)]
        async fn receive_directory(
            update: $crate::topology::directory::Delivery,
        ) -> Result<(), $crate::topology::directory::DirectoryError> {
            use $crate::topology::directory::retained::{self, DIRECTORY};
            retained::receive(&DIRECTORY, update).await
        }

        #[$crate::__canic_update(contract = $crate::topology::directory::ReceiveRoutedDirectory)]
        async fn receive_routed_directory(
            (delivery, roster): (
                $crate::topology::directory::Delivery,
                $crate::topology::routing::Roster,
            ),
        ) -> Result<(), $crate::topology::directory::DirectoryError> {
            use $crate::topology::directory::retained::{self, DIRECTORY};
            retained::receive_with_routes(&DIRECTORY, delivery, Some(roster)).await
        }

        #[$crate::__canic_update(contract = $crate::topology::directory::WithdrawChild)]
        fn withdraw_child(
            child: <$crate::topology::directory::WithdrawChild as $crate::method::Contract>::Input,
        ) -> Result<(), $crate::topology::directory::DirectoryError> {
            $crate::topology::directory::retained::withdraw(child)
        }
    };
}

/// Bounded directory frames and retained records.
pub const DIRECTORY_LIMITS: ic_wire::Limits = ic_wire::Limits {
    bytes: 64 * 1024,
    allocation: 2 * 1024 * 1024,
    nodes: 65_536,
    depth: 12,
};

/// Recipient-local persistence under the application's existing Storage bootstrap.
#[cfg(feature = "storage")]
pub mod retained {
    use super::DirectoryError;
    use super::{DIRECTORY_LIMITS, Delivery, Directory, Hop, Principal, check_name};
    use ic_storage::{MemoryBacking, MemoryRuntime, StableKey, adapter::StableBTreeMap};

    #[derive(Clone, serde::Deserialize, serde::Serialize)]
    struct Child {
        hop: Hop,
        acknowledged: Option<u64>,
    }

    #[derive(Clone, serde::Deserialize, serde::Serialize)]
    struct Record {
        publisher: Principal,
        canister_type: String,
        generation: Option<[u8; 32]>,
        current: Option<Directory>,
        backup_timing: Option<super::BackupTiming>,
    }

    /// A recipient's retained publisher and service directory.
    pub struct Index<M: MemoryBacking> {
        rows: StableBTreeMap<Vec<u8>, Vec<u8>, M>,
        record: Record,
        routing: Option<crate::topology::routing::Roster>,
    }

    fn child_key(id: Principal) -> Vec<u8> {
        [&[1][..], id.as_slice()].concat()
    }

    fn withdrawn_key(id: Principal, generation: [u8; 32]) -> Vec<u8> {
        [&[2][..], id.as_slice(), &generation].concat()
    }

    // Keep old index bytes distinguishable even when neither layout contains children.
    const INDEX_FRAME: ic_wire::Encoding = ic_wire::Encoding::Frame {
        method: ic_wire::method_id("canic.topology.directory_header.v1"),
        direction: ic_wire::Direction::Response,
    };

    impl<M: MemoryBacking> Index<M> {
        /// Create a direct recipient during installation by its fleet Root.
        /// # Panics
        /// Traps for an installer without a canister identity or an occupied allocation.
        #[must_use]
        pub fn install(runtime: &MemoryRuntime<M>, key: &str, canister_type: &str) -> Self {
            Self::create(
                runtime,
                key,
                ic_platform_runtime::system::caller(),
                canister_type,
            )
        }

        /// Create a descendant index from its Root-approved parent binding.
        /// # Panics
        /// Traps if the installer differs from the supplied Root, the parent is invalid,
        /// or the allocation is already occupied.
        #[must_use]
        pub fn install_child(
            runtime: &MemoryRuntime<M>,
            key: &str,
            install: &crate::topology::Install,
        ) -> Self {
            Self::create(
                runtime,
                key,
                install.installing_parent(),
                &install.canister_type,
            )
        }

        pub(super) fn create(
            runtime: &MemoryRuntime<M>,
            key: &str,
            publisher: Principal,
            canister_type: &str,
        ) -> Self {
            assert_eq!(
                publisher.as_slice().last(),
                Some(&1),
                "directory installer must be a canister"
            );
            check_name(canister_type).expect("invalid directory canister type");
            let record = Record {
                publisher,
                canister_type: canister_type.to_owned(),
                generation: None,
                current: None,
                backup_timing: None,
            };
            let bytes = crate::wire::encode(&record, INDEX_FRAME, DIRECTORY_LIMITS)
                .expect("encode initial directory");
            let lease = runtime
                .open_memory(&StableKey::parse(key).expect("index key"))
                .expect("index lease");
            let mut rows = StableBTreeMap::create(lease);
            rows.insert(vec![0], bytes);
            Self {
                rows,
                record,
                routing: None,
            }
        }

        /// Reopen the directory and the authority retained at install.
        /// # Panics
        /// Traps on missing storage, malformed state or invalid retained authority.
        #[must_use]
        pub fn open(runtime: &MemoryRuntime<M>, key: &str) -> Self {
            let lease = runtime
                .open_memory(&StableKey::parse(key).expect("index key"))
                .expect("index lease");
            let rows = StableBTreeMap::<Vec<u8>, Vec<u8>, M>::load(lease);
            let bytes = rows.get(&vec![0]).expect("missing directory header");
            let record: Record = crate::wire::decode(&bytes, INDEX_FRAME, DIRECTORY_LIMITS)
                .expect("retained service directory");
            assert_eq!(
                record.publisher.as_slice().last(),
                Some(&1),
                "invalid directory publisher"
            );
            check_name(&record.canister_type).expect("invalid retained directory canister type");
            assert_eq!(
                record.generation.is_some(),
                record.current.is_some(),
                "invalid directory generation"
            );
            if let Some(directory) = &record.current {
                directory
                    .validate()
                    .expect("invalid retained service directory");
            }
            use crate::{method::Contract, topology::routing::ActivateRoutingGroups};
            let routing = rows.get(&vec![3]).map(|bytes| {
                let roster =
                    ActivateRoutingGroups::decode_request(&bytes).expect("retained routing groups");
                roster.validate().expect("valid routing groups");
                roster
            });
            Self {
                rows,
                record,
                routing,
            }
        }

        /// Last accepted routing generation, locally available after reopen.
        #[must_use]
        pub fn routing(&self) -> Option<&crate::topology::routing::Roster> {
            self.routing.as_ref()
        }

        /// Immediate publisher retained at installation.
        #[must_use]
        pub const fn publisher(&self) -> Principal {
            self.record.publisher
        }

        /// Last committed revision, available without an inter-canister call.
        #[must_use]
        pub const fn current(&self) -> Option<&Directory> {
            self.record.current.as_ref()
        }

        /// Last timing assigned to this exact installation.
        #[must_use]
        pub const fn backup_timing(&self) -> Option<super::BackupTiming> {
            self.record.backup_timing
        }

        /// Role retained independently of service directory membership.
        #[must_use]
        pub fn canister_type(&self) -> &str {
            &self.record.canister_type
        }

        fn decode_child(&self, key: &[u8], bytes: &[u8]) -> Child {
            let child: Child =
                crate::wire::decode(bytes, ic_wire::Encoding::Payload, DIRECTORY_LIMITS)
                    .expect("retained directory child");
            check_name(&child.hop.canister_type).expect("retained directory child canister type");
            assert!(
                key == child_key(child.hop.canister)
                    && child.hop.canister.as_slice().last() == Some(&1)
                    && child.hop.canister != self.publisher()
                    && child
                        .hop
                        .shard_pool
                        .as_ref()
                        .is_none_or(|p| !p.is_empty() && p.len() <= 64)
                    && self.current().is_some_and(|d| child
                        .acknowledged
                        .is_none_or(|r| r > 0 && r <= d.revision)),
                "invalid retained directory child"
            );
            child
        }

        /// Last confirmed delivery for a known direct child. An absent revision is pending.
        /// # Panics
        /// Traps on a malformed retained child row or mismatched principal.
        #[must_use]
        pub fn child_delivery(&self, child: Principal) -> Option<(Hop, Option<u64>)> {
            let key = child_key(child);
            self.rows.get(&key).map(|bytes| {
                let entry = self.decode_child(&key, &bytes);
                (entry.hop, entry.acknowledged)
            })
        }

        fn children(&self) -> impl Iterator<Item = Child> + '_ {
            self.rows
                .range(vec![1]..vec![2])
                .map(|entry| self.decode_child(entry.key(), &entry.value()))
        }

        /// Direct children of this canister type that confirmed at least one directory delivery.
        /// Includes unnamed children even while a newer revision awaits delivery.
        pub fn acknowledged_children<'a>(
            &'a self,
            canister_type: &'a str,
        ) -> impl Iterator<Item = Principal> + 'a {
            self.children().filter_map(move |child| {
                (child.hop.canister_type == canister_type && child.acknowledged.is_some())
                    .then_some(child.hop.canister)
            })
        }

        /// Inspect the pool's acknowledged direct children in the last committed directory.
        pub fn acknowledged_shards<'a>(
            &'a self,
            pool: &'a str,
        ) -> impl Iterator<Item = Principal> + 'a {
            self.children().filter_map(move |child| {
                (child.acknowledged.is_some() && child.hop.shard_pool.as_deref() == Some(pool))
                    .then_some(child.hop.canister)
            })
        }

        /// Validate the IC caller and branch against this receiver, then commit its local projection.
        /// # Errors
        /// Refuses an invalid publisher, target, canister type, path or superseded directory.
        pub fn accept(&mut self, update: &Delivery) -> Result<(), DirectoryError> {
            let receiver = ic_platform_runtime::system::canister_self();
            crate::guard::require_sender(self.publisher())
                .map_err(|_| DirectoryError::Unauthorized)?;
            let first = update.path.first().ok_or(DirectoryError::InvalidDelivery)?;
            if first.canister != receiver || first.canister_type != self.canister_type() {
                return Err(DirectoryError::InvalidDelivery);
            }
            let mut seen = std::collections::BTreeSet::from([self.publisher()]);
            for hop in &update.path {
                check_name(&hop.canister_type).map_err(|_| DirectoryError::InvalidDelivery)?;
                if hop
                    .shard_pool
                    .as_ref()
                    .is_some_and(|pool| pool.is_empty() || pool.len() > 64)
                {
                    return Err(DirectoryError::InvalidDelivery);
                }
                if update.directory.services.iter().any(|row| {
                    row.canister == hop.canister
                        && (row.canister_type != hop.canister_type || hop.shard_pool.is_some())
                }) {
                    return Err(DirectoryError::InvalidDelivery);
                }
                if hop.canister.as_slice().last() != Some(&1) || !seen.insert(hop.canister) {
                    return Err(DirectoryError::InvalidDelivery);
                }
            }
            self.apply(
                &update.directory,
                first.generation,
                update.path.get(1),
                update.backup_timing,
            )
        }

        pub(super) fn acknowledge(
            &mut self,
            directory: &Directory,
            child: &Hop,
        ) -> Result<(), DirectoryError> {
            let rev = directory.revision;
            if self.current() != Some(directory) {
                return Err(DirectoryError::RevisionConflict);
            }
            let (stored, acknowledged) = self
                .child_delivery(child.canister)
                .ok_or(DirectoryError::GenerationChanged)?;
            if &stored != child {
                return Err(DirectoryError::GenerationChanged);
            }
            if acknowledged != Some(rev) {
                self.store_child(child, Some(rev));
            }
            Ok(())
        }

        pub(super) fn withdraw(
            &mut self,
            target: (Principal, [u8; 32]),
        ) -> Result<(), DirectoryError> {
            if self
                .child_delivery(target.0)
                .is_some_and(|(hop, _)| hop.generation == target.1)
            {
                self.rows.remove(&child_key(target.0));
            }
            self.rows
                .insert(withdrawn_key(target.0, target.1), Vec::new());
            Ok(())
        }

        fn store_child(&mut self, hop: &Hop, acknowledged: Option<u64>) {
            let bytes = crate::wire::encode(
                &Child {
                    hop: hop.clone(),
                    acknowledged,
                },
                ic_wire::Encoding::Payload,
                DIRECTORY_LIMITS,
            )
            .expect("encode validated child");
            self.rows.insert(child_key(hop.canister), bytes);
        }

        fn save(&mut self, record: Record) -> Result<(), DirectoryError> {
            let bytes = crate::wire::encode(&record, INDEX_FRAME, DIRECTORY_LIMITS)
                .map_err(|_| DirectoryError::Capacity)?;
            self.rows.insert(vec![0], bytes);
            self.record = record;
            Ok(())
        }

        pub(super) fn apply(
            &mut self,
            next: &Directory,
            generation: [u8; 32],
            child: Option<&Hop>,
            assignment: Option<super::BackupTiming>,
        ) -> Result<(), DirectoryError> {
            next.validate()
                .map_err(|_| DirectoryError::InvalidDelivery)?;
            if let Some(current) = self.current()
                && current != next
                && current.revision >= next.revision
            {
                return Err(DirectoryError::RevisionConflict);
            }
            if self
                .record
                .generation
                .is_some_and(|current| current != generation)
            {
                return Err(DirectoryError::GenerationChanged);
            }
            if let Some(current) = self.current()
                && current.revision < next.revision
                && !current
                    .services
                    .iter()
                    .all(|service| next.services.contains(service))
            {
                return Err(DirectoryError::RevisionConflict);
            }
            let mut insert = None;
            if let Some(child) = child {
                if self
                    .rows
                    .contains_key(&withdrawn_key(child.canister, child.generation))
                {
                    return Err(DirectoryError::Withdrawn);
                }
                match self.child_delivery(child.canister) {
                    Some((stored, _)) if &stored != child => {
                        return Err(DirectoryError::GenerationChanged);
                    }
                    None => insert = Some(child),
                    _ => {}
                }
            }
            let timing = if child.is_none() {
                assignment.or(self.record.backup_timing)
            } else {
                self.record.backup_timing
            };
            if let Some(timing) = timing {
                if timing.revision == 0 || timing.daily_at_utc_secs.is_some_and(|s| s >= 86_400) {
                    return Err(DirectoryError::InvalidDelivery);
                }
                if self
                    .record
                    .backup_timing
                    .is_some_and(|old| old != timing && old.revision >= timing.revision)
                {
                    return Err(DirectoryError::RevisionConflict);
                }
            }
            if self.current() != Some(next) || self.record.backup_timing != timing {
                let mut record = self.record.clone();
                record.generation = Some(generation);
                record.current = Some(next.clone());
                record.backup_timing = timing;
                self.save(record)?;
            }
            if let Some(child) = insert {
                self.store_child(child, None);
            }
            Ok(())
        }
    }

    thread_local! {
        /// This actor's service index. Install or reopen it during application lifecycle.
        pub static DIRECTORY: std::cell::RefCell<Option<Index<ic_storage::DefaultMemoryImpl>>> =
            const { std::cell::RefCell::new(None) };
    }

    /// Durably refuse future deliveries for the exact installation.
    /// # Errors
    /// Requires the retained publisher and sufficient index space.
    pub fn withdraw(target: (Principal, [u8; 32])) -> Result<(), DirectoryError> {
        DIRECTORY.with_borrow_mut(|cell| {
            let index = cell.as_mut().ok_or(DirectoryError::Unavailable)?;
            crate::guard::require_sender(index.publisher())
                .map_err(|_| DirectoryError::Unauthorized)?;
            index.withdraw(target)
        })
    }

    /// Apply the directory locally and forward only the remaining admitted branch.
    /// # Errors
    /// Refuses a foreign publisher, mismatched receiver, invalid branch or unconfirmed hop.
    /// # Panics
    /// Requires an installed canister with an open index.
    pub async fn receive<M: MemoryBacking + 'static>(
        index: &'static std::thread::LocalKey<std::cell::RefCell<Option<Index<M>>>>,
        update: Delivery,
    ) -> Result<(), DirectoryError> {
        receive_with_routes(index, update, None).await
    }

    /// Validate the same publisher and installation path before updating the membership cache.
    /// # Errors
    /// Rejects stale or conflicting membership, invalid delivery or an unconfirmed child.
    /// # Panics
    /// Requires the installed service index.
    pub async fn receive_with_routes<M: MemoryBacking + 'static>(
        index: &'static std::thread::LocalKey<std::cell::RefCell<Option<Index<M>>>>,
        mut update: Delivery,
        roster: Option<crate::topology::routing::Roster>,
    ) -> Result<(), DirectoryError> {
        use crate::{method::Contract, topology::routing::ActivateRoutingGroups};
        index.with_borrow_mut(|slot| {
            let index = slot.as_mut().expect("open service index");
            crate::guard::require_sender(index.publisher())
                .map_err(|_| DirectoryError::Unauthorized)?;
            let replacement = if let Some(new) = &roster
                && index.routing.as_ref() != Some(new)
            {
                new.validate()
                    .map_err(|_| DirectoryError::InvalidDelivery)?;
                if index
                    .routing
                    .as_ref()
                    .is_some_and(|old| old.generation >= new.generation)
                {
                    return Err(DirectoryError::RevisionConflict);
                }
                Some((
                    new,
                    ActivateRoutingGroups::encode_request(new)
                        .map_err(|_| DirectoryError::Capacity)?,
                ))
            } else {
                None
            };
            index.accept(&update)?;
            if let Some((new, bytes)) = replacement {
                index.rows.insert(vec![3], bytes);
                index.routing = Some(new.clone());
            }
            Ok(())
        })?;
        update.path.remove(0);
        let Some(child) = update.path.first().cloned() else {
            return Ok(());
        };
        let reply = if let Some(roster) = roster {
            crate::method::call::<super::ReceiveRoutedDirectory>(
                child.canister,
                5,
                &(update.clone(), roster),
            )
            .await
        } else {
            crate::method::call::<super::ReceiveDirectory>(child.canister, 5, &update).await
        };
        reply.map_err(|_| DirectoryError::ChildUnconfirmed)??;
        index.with_borrow_mut(|slot| {
            let index = slot.as_mut().expect("open service index");
            index.acknowledge(&update.directory, &child)
        })
    }
}

/// Approved stateful service arguments inside the named service declaration.
/// Database identity and verifier trust have independent owners and lengths.
#[derive(Debug, Serialize, Deserialize)]
pub struct DbService {
    /// Application selected incarnation nonce.
    pub nonce: [u8; 16],
    /// Public half of the installing Root's canister type signer.
    pub issuer_key: [u8; 32],
}

impl DbService {
    const ID: u64 = ic_wire::method_id("canic.db_role_service.v1");
    const FRAME: ic_wire::Encoding = ic_wire::Encoding::Frame {
        method: Self::ID,
        direction: ic_wire::Direction::Request,
    };
    /// Inspect an application input for the stateful receiver trust frame.
    /// # Errors
    /// Rejects malformed bindings under the recognized header.
    pub fn decode_if_present(bytes: &[u8]) -> Result<Option<Self>, &'static str> {
        if bytes
            .first_chunk()
            .is_some_and(|header| ic_wire::validate_request_header(Self::ID, header).is_ok())
        {
            return Self::decode(bytes).map(Some);
        }
        Ok(None)
    }

    /// Read DB bindings when an Auth receiver declares a named service.
    /// # Errors
    /// Refuses missing or malformed bindings and a different installing Root.
    pub fn from_receiver(bytes: &[u8], root: Principal) -> Result<Option<Self>, &'static str> {
        #[cfg(feature = "auth")]
        if crate::auth::install::Install::is_frame(bytes) {
            let receiver = crate::auth::install::Install::decode(bytes)
                .map_err(|_| "malformed receiver installation")?;
            if receiver.application.first_chunk().is_some_and(|header| {
                ic_wire::validate_request_header(
                    ic_wire::method_id("canic.managed_service_install.v1"),
                    header,
                )
                .is_ok()
            }) {
                if receiver.root != root {
                    return Err("conflicting service Root");
                }
                let service = ServiceInstall::decode(&receiver.application)?;
                return Self::decode(&service.application).map(Some);
            }
        }
        let _ = (bytes, root);
        Ok(None)
    }
    /// Encode the independent bindings.
    /// # Errors
    /// Refuses a zero nonce or a framing failure.
    pub fn encode(&self) -> Result<Vec<u8>, &'static str> {
        if self.nonce == [0; 16] {
            return Err("zero installation nonce");
        }
        crate::wire::encode(self, Self::FRAME, super::LIMITS).map_err(|_| "DB service frame")
    }
    /// Open the exact approved frame.
    /// # Errors
    /// Refuses a malformed frame or zero nonce.
    pub fn decode(bytes: &[u8]) -> Result<Self, &'static str> {
        let value: Self = crate::wire::decode(bytes, Self::FRAME, super::LIMITS)
            .map_err(|_| "DB service frame")?;
        if value.nonce == [0; 16] {
            return Err("zero installation nonce");
        }
        Ok(value)
    }
}
