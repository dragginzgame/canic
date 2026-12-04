//! Guided and individual deployment stages share reviews and effect owners.
use crate::{
    Output,
    args::{DeploymentStage, FleetCommand, PlacementStage},
    progress, status,
};
use canic_host::{
    Error, Result,
    deployment::{self, BootstrapReview},
};
use std::io::{IsTerminal, Write};
use std::time::Duration;

pub(crate) fn confirm(stage: &str) -> Result<bool> {
    eprint!("Approve {stage}? [y/N] ");
    std::io::stderr()
        .flush()
        .map_err(|e| Error::Invalid(e.to_string()))?;
    let mut answer = String::new();
    std::io::stdin()
        .read_line(&mut answer)
        .map_err(|e| Error::Invalid(e.to_string()))?;
    Ok(matches!(
        answer.trim().to_ascii_lowercase().as_str(),
        "y" | "yes"
    ))
}

pub(crate) async fn run(command: &FleetCommand, json: bool) -> Result<Output> {
    let (operator, guided) = match command {
        FleetCommand::Deploy(op) => (op, true),
        FleetCommand::Bootstrap(s) => (s.operator(), false),
        FleetCommand::Placement(s) => (s.operator(), false),
        _ => unreachable!(),
    };
    if guided && (json || !std::io::stdin().is_terminal() || !std::io::stderr().is_terminal()) {
        return Err(Error::Invalid("guided deploy requires an interactive terminal; use fleet bootstrap review/apply and fleet placement review/apply for automation".into()));
    }
    let resolved = operator
        .scope
        .selection
        .base
        .resolve(operator.scope.state_dir.as_deref())?;
    let identity = &operator.identity;
    let controller = canic_host::signing_principal(identity, &operator.signer.icp_bin)?;
    let fleet = &resolved.fleet;
    let app = &resolved.config.apps[&fleet.app];
    let declaration = &app.fleets[&fleet.fleet];
    let mut targets = Vec::new();
    if let Some(initial) = &declaration.initial_subnet {
        if operator.local_routing_canister.is_some() {
            return Err(Error::Invalid(
                "a declared subnet instance owns its local_routing_canister in canic.toml".into(),
            ));
        }
        if let Some(instance) = &operator.scope.selection.subnet {
            targets.push((
                instance,
                app.select_subnet(fleet, instance)?,
                instance != initial,
            ));
        } else {
            targets.push((initial, fleet.clone(), false));
            if guided {
                for instance in declaration.subnets.keys().filter(|i| *i != initial) {
                    targets.push((instance, app.select_subnet(fleet, instance)?, true));
                }
            }
        }
    }
    let execute = async |fleet: &canic_host::SelectedFleet,
                         addition: Option<deployment::SubnetDeployment>| {
        run_stage(
            command,
            json,
            operator,
            &resolved,
            fleet,
            &controller,
            addition,
        )
        .await
    };
    if targets.is_empty() {
        let addition = operator
            .scope
            .selection
            .subnet
            .as_deref()
            .map(|s| {
                deployment::SubnetDeployment::open(
                    &resolved.journal,
                    fleet,
                    &controller,
                    s,
                    operator.local_routing_canister.as_deref(),
                )
            })
            .transpose()?;
        return execute(fleet, addition).await.map(|(output, _)| output);
    }
    let mut results = String::new();
    for (name, selected, additional) in targets {
        if guided {
            eprintln!(
                "Subnet instance {name} · {}",
                declaration.subnets[name].subnet
            );
        }
        let addition = additional
            .then(|| {
                deployment::SubnetDeployment::open_instance(
                    &resolved.journal,
                    fleet,
                    &selected,
                    &controller,
                    declaration.subnets[name].local_routing_canister.as_deref(),
                )
            })
            .transpose()?;
        let (output, complete) = execute(&selected, addition).await?;
        if !guided {
            return Ok(output);
        }
        if let Output::Text(message) = output {
            results.push_str(&format!("{name}: {message}"));
        }
        if !complete {
            return Ok(Output::Text(results));
        }
    }
    if guided
        && operator.scope.selection.subnet.is_none()
        && let Some(review) =
            deployment::routing::review(&resolved.journal, fleet, app, &controller).await?
    {
        let (old, next) = review.membership();
        let generation = next.generation;
        if old != next {
            eprintln!(
                "Current routing groups\n{}\nProposed routing groups\n{}",
                serde_json::to_string_pretty(old).map_err(|e| Error::Invalid(e.to_string()))?,
                serde_json::to_string_pretty(next).map_err(|e| Error::Invalid(e.to_string()))?
            );
            if !confirm("routing group activation")? {
                results.push_str("Routing membership awaiting approval.\n");
                return Ok(Output::Text(results));
            }
        }
        review.apply(identity, &operator.signer.icp_bin).await?;
        results.push_str(&format!("Routing generation {generation} active. Subnet Roots accepted the roster for distribution.\n"));
    }
    Ok(Output::Text(results))
}

async fn run_stage(
    command: &FleetCommand,
    json: bool,
    operator: &crate::args::DeploymentArgs,
    resolved: &crate::args::ResolvedFleet,
    fleet: &canic_host::SelectedFleet,
    controller: &str,
    addition: Option<deployment::SubnetDeployment>,
) -> Result<(Output, bool)> {
    let identity = &operator.identity;
    let guided = matches!(command, FleetCommand::Deploy(_));
    let path = resolved.path.as_path();
    let icp = &operator.signer.icp_bin;
    let (journal, fleet) = addition
        .as_ref()
        .map_or((resolved.journal.as_path(), fleet), |subnet| {
            (subnet.journal(), subnet.fleet())
        });
    let output = |value: serde_json::Value, text: String| {
        (
            if json {
                Output::Json(value)
            } else {
                Output::Text(text)
            },
            true,
        )
    };
    if let FleetCommand::Placement(PlacementStage::Discard { digest, .. }) = command {
        deployment::discard_placement(journal, fleet, digest, controller)?;
        return Ok(output(
            serde_json::json!({"operation":digest,"discarded":true}),
            format!("Discarded unused placement review {digest}.\n"),
        ));
    }
    if !matches!(command, FleetCommand::Placement(_)) {
        let digest = if let FleetCommand::Bootstrap(DeploymentStage::Apply { digest, .. }) = command
        {
            Some(digest.clone())
        } else {
            let review = if let Some(subnet) = &addition {
                subnet.bootstrap(path)?
            } else {
                deployment::bootstrap(journal, path, fleet, controller)?
            };
            match &review {
                BootstrapReview::Create {
                    operation,
                    fleet_plan,
                } => {
                    let text = status::fleet_preview(operation, fleet_plan, journal)?;
                    if !guided {
                        let next =
                            progress::next(command, operation, "apply", Some(identity), None);
                        return Ok(output(serde_json::json!(review), format!("{text}{next}")));
                    }
                    eprintln!("Bootstrap\n{text}");
                    if !deployment::bootstrap_started(journal, operation)? && !confirm("bootstrap")?
                    {
                        return Ok((Output::Text("Bootstrap awaiting approval.\n".into()), false));
                    }
                    Some(operation.clone())
                }
                BootstrapReview::Unchanged { operation } => {
                    let text = format!("Bootstrap complete ({operation}).");
                    if !guided {
                        return Ok(output(serde_json::json!(review), format!("{text}\n")));
                    }
                    eprintln!("{text}");
                    None
                }
            }
        };
        if let Some(digest) = digest {
            if let Some(subnet) = &addition {
                subnet.check_bootstrap(&digest)?;
            }
            let result = deployment::wait_for_bootstrap(
                journal,
                fleet,
                &digest,
                identity,
                icp,
                Duration::from_secs(180),
                Duration::from_secs(1),
            )
            .await?;
            if !result.bootstrap_complete() {
                return Err(Error::Blocked(format!(
                    "bootstrap {digest} is pending; resume the same deployment"
                )));
            }
            if !guided {
                return Ok(output(
                    serde_json::json!(result),
                    format!("Bootstrap complete ({digest}).\n"),
                ));
            }
            eprintln!("Bootstrap complete ({digest}).");
        }
    }
    let digest = if let FleetCommand::Placement(PlacementStage::Stage(DeploymentStage::Apply {
        digest,
        ..
    })) = command
    {
        digest.clone()
    } else {
        let review = if let Some(subnet) = &addition {
            subnet.placement(path)?
        } else {
            deployment::placement(journal, path, fleet, controller)?
        };
        let Some(review) = review else {
            return Ok(output(
                serde_json::json!({"placement":"not_configured"}),
                "No placement pools declared.\n".into(),
            ));
        };
        let text = status::placement_terms(&review.terms)?;
        let text = format!(
            "{}Placement digest: {}\nSetup signing deadline (Unix ns): {}\n",
            text, review.operation, review.expires_at_ns
        );
        if review.needs_new_review {
            let next = progress::next(command, &review.operation, "discard", Some(identity), None);
            let message =
                format!("{text}This unused review has too little time left to sign.{next}");
            return if guided {
                Err(Error::Blocked(message))
            } else {
                Ok(output(serde_json::json!(review), message))
            };
        }
        if !guided {
            let next = progress::next(command, &review.operation, "apply", Some(identity), None);
            return Ok(output(serde_json::json!(review), format!("{text}{next}")));
        }
        if review.complete {
            return Ok((
                Output::Text(format!("Placement complete ({}).\n", review.operation)),
                true,
            ));
        }
        eprintln!("{text}");
        if !review.started && !confirm("placement")? {
            return Ok((Output::Text("Placement awaiting approval.\n".into()), false));
        }
        review.operation
    };
    deployment::apply_placement(journal, fleet, &digest, identity, icp).await?;
    Ok(output(
        serde_json::json!({"operation":digest,"stage":"placement","complete":true}),
        format!("Placement complete ({digest}).\n"),
    ))
}
