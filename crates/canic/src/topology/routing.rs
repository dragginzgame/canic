//! Locally cached fleet routing by highest random weight over subnet principals.
use super::directory::{DIRECTORY_LIMITS, check_name};
use crate::method::Contract;
use ic_platform_types::Principal;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// One installed service and its stable routing identity.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "inspection", derive(ic_wire::WireSchema))]
pub struct Destination {
    /// HRW identity of this destination.
    pub subnet: Principal,
    /// Current installed service address.
    pub hub: Principal,
}

/// All subnet instances providing one selected service.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "inspection", derive(ic_wire::WireSchema))]
pub struct Group {
    /// Fleet-local group name.
    pub name: String,
    /// Installed service slot shared by the instances.
    pub service: String,
    /// Ordered by raw subnet principal bytes.
    pub members: Vec<Destination>,
}

impl Group {
    /// Select using only cached membership. On a score tie the lower subnet bytes win.
    #[must_use]
    pub fn route(&self, key: &[u8]) -> Option<&Destination> {
        let mut prefix = Sha256::new();
        prefix.update(b"canic.subnet-hrw.v1\0");
        prefix.update((key.len() as u64).to_be_bytes());
        prefix.update(key);
        self.members.iter().max_by_key(|m| {
            let score = prefix.clone().chain_update(m.subnet.as_slice()).finalize();
            (score, std::cmp::Reverse(m.subnet.as_slice()))
        })
    }
}

/// Operator-approved fleet-wide snapshot. The initial empty view is generation zero.
#[derive(Clone, Default, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "inspection", derive(ic_wire::WireSchema))]
pub struct Roster {
    /// Compare-and-set generation for the complete membership.
    pub generation: u64,
    /// Canonical groups sorted by name.
    pub groups: Vec<Group>,
}

impl Roster {
    /// Verify canonical, unambiguous membership and the distribution frame budget.
    /// # Errors
    /// Rejects invalid names, duplicate identities or an oversized snapshot.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.generation == 0 && !self.groups.is_empty()
            || self.groups.windows(2).any(|g| g[0].name >= g[1].name)
        {
            return Err("invalid routing generation or group order");
        }
        for group in &self.groups {
            check_name(&group.name)?;
            check_name(&group.service)?;
            let mut hubs = std::collections::BTreeSet::new();
            if group.members.is_empty()
                || group
                    .members
                    .windows(2)
                    .any(|m| m[0].subnet.as_slice() >= m[1].subnet.as_slice())
                || group.members.iter().any(|m| {
                    m.subnet == Principal::management_canister()
                        || m.subnet == Principal::anonymous()
                        || m.hub.as_slice().last() != Some(&1)
                        || !hubs.insert(m.hub)
                })
            {
                return Err("invalid routing members");
            }
        }
        // Leave room for a directory delivery and IC call framing.
        crate::wire::encode(
            self,
            ic_wire::Encoding::Payload,
            ic_wire::Limits {
                bytes: 32768,
                ..DIRECTORY_LIMITS
            },
        )
        .map_err(|_| "routing snapshot exceeds its distribution budget")?;
        Ok(())
    }

    /// Lookup using this snapshot alone.
    #[must_use]
    pub fn route(&self, group: &str, key: &[u8]) -> Option<Principal> {
        let i = self
            .groups
            .binary_search_by(|g| g.name.as_str().cmp(group))
            .ok()?;
        Some(self.groups[i].route(key)?.hub)
    }
}

/// Select a service from this installation's cached roster without issuing an IC call.
/// Returns `None` until the directory receives the group.
#[cfg(feature = "storage")]
#[must_use]
pub fn route(group: &str, key: &[u8]) -> Option<Principal> {
    super::directory::retained::DIRECTORY
        .with_borrow(|index| index.as_ref()?.routing()?.route(group, key))
}

/// Read the current snapshot only if its generation differs from the caller's cache.
pub struct ReadRoutingGroups;
impl Contract for ReadRoutingGroups {
    const NAME: &'static str = "read_routing_groups";
    const ID: u64 = ic_wire::method_id("canic.coordinator.read_routing_groups.v1");
    const REPLY: ic_wire::Limits = DIRECTORY_LIMITS;
    type Input = Option<u64>;
    type Output = Option<Roster>;
}

/// Read a recipient's cached generation without contacting its Root or Coordinator.
pub struct ReadCachedRoutingGroups;
impl Contract for ReadCachedRoutingGroups {
    const NAME: &'static str = "canic_read_routing_groups";
    const ID: u64 = ic_wire::method_id("canic.topology.read_routing_groups.v1");
    const REPLY: ic_wire::Limits = DIRECTORY_LIMITS;
    type Input = Option<u64>;
    type Output = Option<Roster>;
}

/// Select a fresh complete generation under the Coordinator controller's approval.
pub struct ActivateRoutingGroups;
impl Contract for ActivateRoutingGroups {
    const NAME: &'static str = "activate_routing_groups";
    const ID: u64 = ic_wire::method_id("canic.coordinator.activate_routing_groups.v1");
    const REQUEST: ic_wire::Limits = DIRECTORY_LIMITS;
    type Input = Roster;
    type Output = Result<(), RoutingError>;
}

/// Read the exact installed address for a named service on the addressed Root.
pub struct ReadRoutingService;
impl Contract for ReadRoutingService {
    const NAME: &'static str = "read_routing_service";
    const ID: u64 = ic_wire::method_id("canic.root.read_routing_service.v1");
    type Input = String;
    type Output = Option<Principal>;
}

/// Fetch from Root's bound Coordinator and start the normal local cascade.
pub struct RefreshRoutingGroups;
impl Contract for RefreshRoutingGroups {
    const NAME: &'static str = "refresh_routing_groups";
    const ID: u64 = ic_wire::method_id("canic.root.refresh_routing_groups.v1");
    type Input = ();
    type Output = Result<u64, RoutingError>;
}

/// Refusals from snapshot activation or refresh.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "inspection", derive(ic_wire::WireSchema))]
pub enum RoutingError {
    /// Invalid snapshot membership or frame size.
    Invalid,
    /// A different generation already won.
    Conflict,
    /// An expected installation or enrollment could not be confirmed.
    Unverified,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adding_removing_and_replacing_destinations_preserves_unaffected_wallets() {
        let member = |i| Destination {
            subnet: Principal::from_slice(&[i, 2]),
            hub: Principal::from_slice(&[i, 1]),
        };
        let mut group = Group {
            name: "discovery".into(),
            service: "hub".into(),
            members: (1..=4).map(member).collect(),
        };
        let routes = |g: &Group| {
            (0..1024u32)
                .map(|key| g.route(&key.to_be_bytes()).unwrap().subnet)
                .collect::<Vec<_>>()
        };
        let original = routes(&group);
        group.members.push(member(5));
        for (key, winner) in [
            (&[][..], 1),
            (&[1, 2, 3][..], 2),
            (&[255][..], 3),
            (&[0, 0, 0, 1][..], 4),
        ] {
            assert_eq!(group.route(key), Some(&member(winner)));
        }
        let expanded = routes(&group);
        assert!(
            original
                .iter()
                .zip(&expanded)
                .all(|(old, new)| old == new || *new == member(5).subnet)
        );
        assert!(expanded.contains(&member(5).subnet));
        group.members.reverse();
        group.members[1].hub = Principal::from_slice(&[10, 1]);
        assert_eq!(routes(&group), expanded);
        group.members.remove(0);
        assert_eq!(routes(&group), original);
    }
}
