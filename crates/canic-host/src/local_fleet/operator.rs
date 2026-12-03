//! Bind local first-start placement terms atomically with the selected operator.
use super::exists;
use crate::{Error, FleetDeclaration, Result, artifact, store, supplier};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Deserialize, Serialize)]
#[serde(untagged, deny_unknown_fields)]
pub(super) enum Operator {
    Plain(String),
    // Historical first-start binding. Never renew its absolute deadline.
    Window {
        controller: String,
        seconds: u64,
        first_start_ns: u64,
        expires_at_ns: u64,
        terms: String,
    },
    ReviewWindow {
        controller: String,
        #[serde(rename = "review_window_secs")]
        seconds: u64,
        terms: String,
    },
}

impl Operator {
    pub(super) fn principal(&self) -> &str {
        match self {
            Self::Plain(controller)
            | Self::Window { controller, .. }
            | Self::ReviewWindow { controller, .. } => controller,
        }
    }

    fn terms(decl: &FleetDeclaration) -> Result<String> {
        Ok(artifact::digest(
            &serde_json::to_vec(&(&decl.policy.shard_pools, &decl.policy.registry))
                .map_err(supplier)?,
        ))
    }

    // Resolve on a local declaration only. The resulting absolute terms go through
    // the same approval checks as a fleet configured with explicit deadlines.
    pub(super) fn resolve(&self, decl: &mut FleetDeclaration) -> Result<Option<u64>> {
        let requested = decl.placement_window_secs();
        let mismatch = || {
            Error::Blocked("local placement window or covered terms differ from the first-start binding; restore the original declaration".into())
        };
        if let Self::ReviewWindow { seconds, terms, .. } = self {
            if requested != Some(*seconds) || *terms != Self::terms(decl)? {
                return Err(mismatch());
            }
            decl.local_placement_window_secs = None;
            decl.policy.review_window_secs = Some(*seconds);
            return Ok(None);
        }
        let Self::Window {
            seconds,
            first_start_ns,
            expires_at_ns,
            terms,
            ..
        } = self
        else {
            return if requested.is_none() {
                Ok(None)
            } else {
                Err(mismatch())
            };
        };
        if requested != Some(*seconds)
            || seconds
                .checked_mul(1_000_000_000)
                .and_then(|ns| first_start_ns.checked_add(ns))
                != Some(*expires_at_ns)
            || *terms != Self::terms(decl)?
        {
            return Err(mismatch());
        }
        decl.local_placement_window_secs = None;
        decl.policy.set_local_deadline(*expires_at_ns);
        Ok(Some(*expires_at_ns))
    }
}

pub(super) fn bind(
    dir: &Path,
    journal: &Path,
    controller: &str,
    decl: &mut FleetDeclaration,
) -> Result<Option<u64>> {
    let binding = dir.join("controller.json");
    let existing = exists(&binding)?;
    let _journal;
    let operator = if existing {
        let prior: Operator = store::json(&binding)?;
        if prior.principal() != controller {
            return Err(Error::Blocked(
                "selected ICP identity differs from the retained local fleet controller".into(),
            ));
        }
        prior
    } else {
        _journal = store::Store::open(journal)?;
        let (operations, issues) = crate::fleet::operation_ids(journal, false)?;
        if !operations.is_empty()
            || !issues.is_empty()
            || exists(&dir.join("connection.json"))?
            || exists(&dir.join("issuer-intent.json"))?
            || exists(&dir.join("issuer.json"))?
            || exists(&dir.join("pool-approvals.json"))?
            || (decl.placement_window_secs().is_some() && exists(&dir.join("network.json"))?)
        {
            return Err(Error::Blocked("local fleet controller binding is missing; restore the original controller.json before restarting".into()));
        }
        if let Some(seconds) = decl.placement_window_secs() {
            if seconds <= crate::signed::SIGNING_WINDOW_NS / 1_000_000_000 {
                return Err(Error::Invalid(format!(
                    "local_placement_window_secs = {seconds}; fresh placement requires 301–604800 seconds to allow more than five minutes for signing"
                )));
            }
            Operator::ReviewWindow {
                controller: controller.into(),
                seconds,
                terms: Operator::terms(decl)?,
            }
        } else {
            Operator::Plain(controller.into())
        }
    };
    let deadline = operator.resolve(decl)?;
    if !existing {
        let mut policy = decl.policy.clone();
        policy.begin_review_window(crate::now()?)?;
        crate::config::sharding::placement_deadlines(&policy)?;
        store::put_json(&binding, &operator)?;
    }
    Ok(deadline)
}

#[cfg(test)]
mod tests {
    use super::*;
    const SOURCE: &str = include_str!("../../../../apps/examples/user-directory/canic.toml");

    #[test]
    fn shard_and_registry_keep_one_deadline_across_retries() {
        let config: crate::Config = toml::from_str(SOURCE).unwrap();
        let mut declaration = config.apps["user-directory"].fleets["local"].clone();
        assert_eq!(declaration.local_placement_window_secs, None);
        declaration.policy.registry = Some(
            toml::from_str(
                r#"
component="project"
root="root"
store="store"
release={name="project",version="1"}
max_instances=2
creation_budget=1000
"#,
            )
            .unwrap(),
        );
        let dir = crate::tests::temp_workspace();
        let journal = dir.path().join("journal");
        let start = |who, config: &mut FleetDeclaration| bind(dir.path(), &journal, who, config);
        let mut first = declaration.clone();
        assert_eq!(start("operator", &mut first).unwrap(), None);
        assert!(first.policy.shard_pools[0].expires_at_ns.is_none());
        let review_time = crate::now().unwrap() + 10_000_000_000;
        first.policy.begin_review_window(review_time).unwrap();
        let deadline = review_time + 604_800_000_000_000;
        assert_eq!(first.policy.shard_pools[0].expires_at_ns, Some(deadline));
        assert_eq!(first.policy.registry.unwrap().expires_at_ns, Some(deadline));
        let binding = dir.path().join("controller.json");
        let initial = std::fs::read(&binding).unwrap();
        assert_eq!(start("operator", &mut declaration.clone()).unwrap(), None);
        assert!(start("other", &mut declaration.clone()).is_err());
        let mut changed = declaration.clone();
        changed.policy.shard_pools[0].creation_budget += 1;
        assert!(start("operator", &mut changed).is_err());
        let mut changed = declaration.clone();
        changed.local_placement_window_secs = Some(60);
        assert!(start("operator", &mut changed).is_err());
        assert_eq!(std::fs::read(&binding).unwrap(), initial);
        let expired = Operator::Window {
            controller: "operator".into(),
            seconds: 604800,
            first_start_ns: 1,
            expires_at_ns: 604_800_000_000_001,
            terms: Operator::terms(&declaration).unwrap(),
        };
        std::fs::write(&binding, serde_json::to_vec(&expired).unwrap()).unwrap();
        let mut restored = declaration.clone();
        assert_eq!(
            start("operator", &mut restored).unwrap(),
            Some(604_800_000_000_001)
        );
        assert!(
            crate::config::sharding::placement_deadlines(&restored.policy)
                .unwrap_err()
                .to_string()
                .contains("expired")
        );
        std::fs::remove_file(binding).unwrap();
        std::fs::write(dir.path().join("network.json"), "{}").unwrap();
        assert!(
            start("operator", &mut declaration)
                .unwrap_err()
                .to_string()
                .contains("restore")
        );
    }

    #[test]
    fn local_start_honors_explicit_deadlines_and_shorter_windows() {
        let config: crate::Config = toml::from_str(SOURCE).unwrap();
        let mut declaration = config.apps["user-directory"].fleets["local"].clone();
        let dir = crate::tests::temp_workspace();
        let journal = dir.path().join("journal");
        let absolute = crate::now().unwrap() + 600_000_000_000;
        declaration.policy.shard_pools[0].expires_at_ns = Some(absolute);
        let mut incomplete = declaration.clone();
        let mut extra_pool = incomplete.policy.shard_pools[0].clone();
        extra_pool.expires_at_ns = None;
        incomplete.policy.shard_pools.push(extra_pool);
        assert!(
            bind(dir.path(), &journal, "operator", &mut incomplete)
                .unwrap_err()
                .to_string()
                .contains("expires_at_ns is missing")
        );
        assert!(!dir.path().join("controller.json").exists());
        assert_eq!(
            bind(dir.path(), &journal, "operator", &mut declaration).unwrap(),
            None
        );
        assert_eq!(
            declaration.policy.shard_pools[0].expires_at_ns,
            Some(absolute)
        );

        let dir = crate::tests::temp_workspace();
        declaration.policy.shard_pools[0].expires_at_ns = None;
        declaration.local_placement_window_secs = Some(60);
        assert!(
            bind(
                dir.path(),
                &dir.path().join("journal"),
                "operator",
                &mut declaration
            )
            .unwrap_err()
            .to_string()
            .contains("five minutes")
        );
        assert!(!dir.path().join("controller.json").exists());
    }

    #[test]
    fn relative_window_only_admits_persistent_local_placements_without_absolute_deadlines() {
        let mut config: crate::Config = toml::from_str(SOURCE).unwrap();
        let declaration = config
            .apps
            .get_mut("user-directory")
            .unwrap()
            .fleets
            .get_mut("local")
            .unwrap();
        declaration.local_placement_window_secs = Some(604_800);
        config.validate().unwrap();
        for seconds in [0, 604_801] {
            let mut invalid = config.clone();
            invalid
                .apps
                .get_mut("user-directory")
                .unwrap()
                .fleets
                .get_mut("local")
                .unwrap()
                .local_placement_window_secs = Some(seconds);
            assert!(
                invalid
                    .validate()
                    .unwrap_err()
                    .to_string()
                    .contains("604800")
            );
        }
        let mut conflict = config.clone();
        conflict
            .apps
            .get_mut("user-directory")
            .unwrap()
            .fleets
            .get_mut("local")
            .unwrap()
            .policy
            .shard_pools[0]
            .expires_at_ns = Some(42);
        assert!(
            conflict
                .validate()
                .unwrap_err()
                .to_string()
                .contains("conflicts")
        );
        config
            .apps
            .get_mut("user-directory")
            .unwrap()
            .fleets
            .get_mut("local")
            .unwrap()
            .network = crate::FleetNetwork::Bound(crate::Network::Mainnet);
        assert!(
            config
                .validate()
                .unwrap_err()
                .to_string()
                .contains("persistent local")
        );
    }
}
