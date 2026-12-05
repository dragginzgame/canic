//! Bind a fixture-owned issuer before receiver installation.
use super::exists;
use crate::{Error, Network, Result, config::LocalFixture, store, supplier};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{io::Write as _, path::Path, process::Command, time::Duration};

#[derive(Serialize, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
struct Reservation {
    network: Network,
    controller: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Issuer {
    issuer: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PoolIssuer {
    issuer: String,
    pub(super) key: String,
}

impl PoolIssuer {
    pub(super) fn check(&self, expected: Option<&str>) -> Result<()> {
        if Some(self.issuer.as_str()) != expected || !crate::is_lower_hex_32(&self.key) {
            return Err(Error::Blocked("prepare_pool_issuer must return the exact installed issuer and its public key as 64 lowercase hexadecimal digits".into()));
        }
        if !ic_platform::ed25519::VerifyingKey::from_bytes(&crate::decode_hash(&self.key)?)
            .is_ok_and(|key| !key.is_weak())
        {
            return Err(Error::Blocked(
                "prepare_pool_issuer returned an invalid or weak Ed25519 public key".into(),
            ));
        }
        Ok(())
    }

    pub(super) fn check_review(
        &self,
        name: &str,
        approval: Option<&crate::PoolAuthApproval>,
    ) -> Result<()> {
        if !approval.is_some_and(|a| a.issuer.to_text() == self.issuer && a.terms.key == self.key) {
            return Err(Error::Blocked(format!(
                "pool_auth.{name}: installed issuer or key differs from the placement review; restore the reviewed issuer and key or explicitly authorize rotation"
            )));
        }
        Ok(())
    }
}

pub(super) fn invoke<T: DeserializeOwned>(
    fixture: &LocalFixture,
    path: &Path,
    state_dir: &Path,
    request: &serde_json::Value,
) -> Result<T> {
    let config = path.canonicalize().map_err(supplier)?;
    let base = config
        .parent()
        .ok_or_else(|| Error::Invalid("expected a configuration file".into()))?;
    let program = base
        .join(&fixture.program)
        .canonicalize()
        .map_err(supplier)?;
    let bytes = crate::process::capture_input(
        Command::new(program).current_dir(base),
        ic_host_process::Input::Bytes(serde_json::to_vec(request).map_err(supplier)?),
        64 * 1024,
        8192,
        Duration::from_secs(120),
    )
    .map_err(|error| {
        let mut message = format!(
            "local_fixture.program {:?} failed: {error}",
            fixture.program
        );
        if !error.stderr.is_empty() {
            let saved = (|| -> std::io::Result<_> {
                let mut log = tempfile::Builder::new()
                    .prefix("fixture-")
                    .suffix(".log")
                    .tempfile_in(state_dir)?;
                log.write_all(&error.stderr)?;
                Ok(log.keep()?.1)
            })();
            match saved {
                Ok(path) => message.push_str(&format!("; fixture diagnostic: {}", path.display())),
                Err(reason) => {
                    message.push_str(&format!("; could not save fixture diagnostic: {reason}"))
                }
            }
        }
        Error::Blocked(message)
    })?;
    serde_json::from_slice(&bytes).map_err(supplier)
}

pub(super) fn retained(dir: &Path, network: &Network, controller: &str) -> Result<Option<String>> {
    let intent = dir.join("issuer-intent.json");
    let receipt = dir.join("issuer.json");
    if exists(&intent)? {
        let original: Reservation = store::json(&intent)?;
        if &original.network != network || original.controller != controller {
            return Err(Error::Blocked(
                "local issuer reservation belongs to a different network or operator".into(),
            ));
        }
    } else if exists(&receipt)? {
        return Err(Error::Blocked(
            "local issuer reservation intent is missing".into(),
        ));
    }
    if exists(&receipt)? {
        return Ok(Some(store::json::<Issuer>(&receipt)?.issuer));
    }
    Ok(None)
}

pub(super) async fn reserve(
    fixture: &LocalFixture,
    config: &Path,
    dir: &Path,
    journal: &Path,
    network: &Network,
    controller: &str,
    operator: (&str, &Path),
) -> Result<()> {
    let existing = retained(dir, network, controller)?;
    let intent = dir.join("issuer-intent.json");
    let (identity, icp) = operator;
    let phase = if existing.is_some() {
        "verify_issuer"
    } else {
        let (operations, issues) = crate::fleet::operation_ids(journal, true)?;
        if !operations.is_empty() || !issues.is_empty() || exists(&dir.join("connection.json"))? {
            return Err(Error::Blocked(
                "missing issuer binding for a populated fleet; restore the original evidence"
                    .into(),
            ));
        }
        let recover = exists(&intent)?;
        if !recover {
            store::put_json(
                &intent,
                &Reservation {
                    network: network.clone(),
                    controller: controller.into(),
                },
            )?;
        }
        if recover {
            "recover_issuer"
        } else {
            "reserve_issuer"
        }
    };
    let reply: Issuer = invoke(
        fixture,
        config,
        dir,
        &serde_json::json!({
            "phase":phase, "network":network, "controller":controller, "identity":identity,
            "icp_bin":icp, "settings":fixture.settings, "state_dir":dir.canonicalize().map_err(supplier)?
        }),
    )?;
    let issuer = reply.issuer;
    if existing.as_ref().is_some_and(|prior| prior != &issuer) {
        return Err(Error::Blocked("fixture issuer differs from Canic’s retained binding; restore the original reservation".into()));
    }
    let principal = crate::network::principal(&issuer)?;
    if principal.to_text() != issuer || principal.as_slice().last() != Some(&1) {
        return Err(Error::Invalid(format!(
            "fixture issuer {issuer:?} must be a canonical canister principal"
        )));
    }
    crate::operation::controllers(&network.client()?, principal, controller).await?;
    if existing.is_none() {
        store::put_json(&dir.join("issuer.json"), &Issuer { issuer })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pool_key_requires_the_installed_issuer_and_a_usable_public_key() {
        let mut reply = PoolIssuer {
            issuer: "rrkah-fqaaa-aaaaa-aaaaq-cai".into(),
            key: "ea4a6c63e29c520abef5507b132ec5f9954776aebebe7b92421eea691446d22c".into(),
        };
        assert!(reply.check(Some(&reply.issuer)).is_ok());
        assert!(reply.check(Some("another issuer")).is_err());
        for key in [
            "00".repeat(32),
            "ab".repeat(32),
            "FF".repeat(32),
            String::new(),
        ] {
            reply.key = key;
            assert!(reply.check(Some(&reply.issuer)).is_err());
        }
    }

    #[test]
    fn failed_fixture_keeps_stderr_in_an_operator_only_log() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = crate::tests::temp_workspace();
        let config = dir.path().join("canic.toml");
        let program = dir.path().join("fixture.sh");
        std::fs::write(&config, "").unwrap();
        std::fs::write(
            &program,
            "#!/bin/sh\ncat >/dev/null\necho 'missing verifier' >&2\nexit 1\n",
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let fixture = LocalFixture {
            program: "fixture.sh".into(),
            settings: Default::default(),
        };
        let failure = invoke::<Issuer>(&fixture, &config, dir.path(), &serde_json::json!({}))
            .err()
            .unwrap()
            .to_string();
        assert!(!failure.contains("missing verifier"));
        let (_, log) = failure.split_once("; fixture diagnostic: ").unwrap();
        assert_eq!(std::fs::read(log).unwrap(), b"missing verifier\n");
        assert_eq!(
            std::fs::metadata(log).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn issuer_receipt_requires_its_original_network_and_operator() {
        let dir = crate::tests::temp_workspace();
        let network = Network::Local {
            url: "http://localhost:54321/".into(),
            root_key: "11".repeat(133),
            root_subnet: None,
            routing_canister: "rrkah-fqaaa-aaaaa-aaaaq-cai".into(),
        };
        let id = "rrkah-fqaaa-aaaaa-aaaaq-cai";
        store::put_json(
            &dir.path().join("issuer.json"),
            &Issuer { issuer: id.into() },
        )
        .unwrap();
        assert!(retained(dir.path(), &network, "operator").is_err());
        store::put_json(
            &dir.path().join("issuer-intent.json"),
            &Reservation {
                network: network.clone(),
                controller: "operator".into(),
            },
        )
        .unwrap();
        assert!(retained(dir.path(), &network, "replacement").is_err());
        assert!(retained(dir.path(), &Network::Mainnet, "operator").is_err());
        assert_eq!(
            retained(dir.path(), &network, "operator")
                .unwrap()
                .as_deref(),
            Some(id)
        );
    }
}
