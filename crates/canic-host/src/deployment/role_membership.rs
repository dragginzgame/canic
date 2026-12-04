//! Coordinator role membership for a named, installed source subnet.
use super::{enrollment, installed_instance, original};
use crate::{
    AppConfig, Error, Network, Result, SelectedFleet, network, operation, signed, store::Store,
    supplier,
};
use canic::method::Contract;
use canic_management_protocol::coordinator::{
    Enrollment, ReadRoleMembership, RoleMembershipApproval, SetRoleMembership,
};
use ic_platform_types::Principal;
use std::path::{Path, PathBuf};

/// An enrolled source selected from this fleet's retained Root and Coordinator installations.
pub struct Source {
    member: Enrollment,
    coordinator: Principal,
    module: String,
    network: Network,
    journal: PathBuf,
}

impl Source {
    /// Resolve the selected named subnet from the original fleet journal.
    /// # Errors
    /// Refuses missing or mismatched local installation evidence.
    pub fn open(
        journal: &Path,
        fleet: &SelectedFleet,
        app: &AppConfig,
        subnet: &str,
    ) -> Result<Self> {
        let target = app
            .fleets
            .get(&fleet.fleet)
            .and_then(|f| f.subnets.get(subnet))
            .ok_or_else(|| {
                Error::Invalid(format!(
                    "app {} fleet {} has no declared subnet {subnet:?}",
                    fleet.app, fleet.fleet
                ))
            })?;
        let (installed, _) = installed_instance(journal, fleet, app, subnet)?;
        let slot = installed.config.infrastructure_slot("root")?;
        let root = installed.config.canisters[slot]
            .id
            .as_deref()
            .ok_or_else(|| Error::Blocked("source Root installation is pending".into()))?;
        let (id, bootstrap) = original(journal, fleet)?
            .ok_or_else(|| Error::Blocked("missing initial bootstrap".into()))?;
        let binding = enrollment(&journal.join(id), &bootstrap)?
            .ok_or_else(|| Error::Blocked("role membership requires a Coordinator".into()))?;
        Ok(Self {
            member: Enrollment {
                root: network::principal(root)?,
                subnet: network::placement_subnet(&target.subnet)?,
            },
            coordinator: network::principal(&binding.coordinator)?,
            module: binding.coordinator_module,
            network: fleet.config.network.clone(),
            journal: journal.to_owned(),
        })
    }

    /// Read the exact current revision even when the source Root is offline.
    /// # Errors
    /// Returns Coordinator query and decoding errors.
    pub async fn read(&self) -> Result<RoleMembershipApproval> {
        let request = ReadRoleMembership::encode_request(&self.member.root).map_err(supplier)?;
        let reply = network::query(
            &self.network.client()?,
            self.coordinator,
            ReadRoleMembership::NAME,
            &request,
        )
        .await?;
        Ok(RoleMembershipApproval {
            member: self.member,
            membership: ReadRoleMembership::decode_reply(&reply).map_err(supplier)?,
        })
    }

    /// Submit exactly the operator-specified revision. Coordinator owns replay and key verification.
    /// # Errors
    /// Refuses a mismatched source, controller or Coordinator implementation, signing errors or a stale revision.
    pub async fn apply(
        &self,
        approval: &RoleMembershipApproval,
        identity: &str,
        icp: &Path,
    ) -> Result<()> {
        if approval.member != self.member {
            return Err(Error::Invalid(
                "approval must name the Root and subnet from role-membership show".into(),
            ));
        }
        let _lock = Store::open(&self.journal)?;
        let signer = signed::signing_principal(identity, icp)?;
        let client = self.network.client()?;
        operation::verify_install(&client, self.coordinator, &signer, &self.module).await?;
        let scratch = tempfile::tempdir_in(&self.journal).map_err(supplier)?;
        let reply = signed::operator_call(
            &scratch.path().join("membership"),
            &self.network,
            &signer,
            identity,
            icp,
            &signed::Call {
                canister: self.coordinator,
                effective: self.coordinator,
                method: SetRoleMembership::NAME,
                args: SetRoleMembership::encode_request(approval).map_err(supplier)?,
            },
            &client,
        )
        .await?;
        SetRoleMembership::decode_reply(&reply)
            .map_err(supplier)?
            .map_err(|e| Error::Blocked(format!("Coordinator refused membership: {e:?}")))
    }
}

#[cfg(test)]
mod tests {
    use canic_management_protocol::coordinator::RoleMembership;

    #[test]
    fn withdrawal_requires_an_explicit_null_pin() {
        assert!(serde_json::from_str::<RoleMembership>(r#"{"revision":2}"#).is_err());
        assert!(serde_json::from_str::<RoleMembership>(r#"{"revision":2,"pins":null}"#).is_err());
        assert_eq!(
            serde_json::from_str::<RoleMembership>(r#"{"revision":2,"pin":null}"#).unwrap(),
            RoleMembership {
                revision: 2,
                pin: None
            }
        );
    }
}
