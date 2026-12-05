//! Resolve a fleet plan request before dispatching to its Host owner.
use crate::{
    FleetCommand, Output,
    args::{PlanArgs, ResolvedFleet},
    progress, status,
};
use canic_host::{Error, PlanInput, PublicationInput, Result, SelectedFleet};

pub(crate) fn retained_review(
    journal: &std::path::Path,
    operation: &str,
    plan: &canic_host::Plan,
    json: bool,
) -> Result<Output> {
    if json {
        return Ok(Output::Json(
            serde_json::json!({"operation": operation, "plan": plan}),
        ));
    }
    let text = status::render(&canic_host::status(journal, operation)?, journal)?;
    Ok(Output::Text(format!(
        "{text}\nPlan retained; review before using fleet apply.\n"
    )))
}

enum SlotPlan<'a> {
    Configured,
    Publication(PublicationInput),
    Store {
        root_module: &'a str,
    },
    Managed {
        root_module: &'a str,
        release: &'a str,
    },
}

fn slot_plan<'a>(args: &'a PlanArgs, config: &SelectedFleet, slot: &str) -> Result<SlotPlan<'a>> {
    let Some(root_module) = args.root_module.as_deref() else {
        if args.execute_at.is_some() {
            return Err(Error::Invalid(
                "--execute-at requires a whole-fleet plan or --root-module".into(),
            ));
        }
        return Ok(SlotPlan::Configured);
    };
    let publication = &args.publication;
    if let Some(version) = &publication.publish_version {
        return Ok(SlotPlan::Publication(PublicationInput {
            canister: slot.into(),
            store: publication.store.clone().expect("Clap publication Store"),
            version: version.clone(),
            root_module: root_module.into(),
            store_module: publication
                .store_module
                .clone()
                .expect("Clap publication Store module"),
        }));
    }
    if config
        .config
        .canisters
        .get(slot)
        .is_some_and(|c| c.canister_type.as_deref() == Some("wasm-store"))
    {
        if args.execute_at.is_some() || publication.release.is_some() {
            return Err(Error::Invalid("Store bootstrap accepts neither an application release nor a child dispatch schedule".into()));
        }
        return Ok(SlotPlan::Store { root_module });
    }
    let release = publication.release.as_deref().ok_or_else(|| Error::Invalid("managed child creation and upgrade require --release with a completed Wasm Store publication".into()))?;
    Ok(SlotPlan::Managed {
        root_module,
        release,
    })
}

pub(super) fn run(command: &FleetCommand, args: &PlanArgs, json: bool) -> Result<Output> {
    let ResolvedFleet {
        path: config_path,
        fleet: config,
        journal: state_dir,
        ..
    } = args
        .scope
        .selection
        .resolve_slot(args.scope.state_dir.as_deref(), args.canister.as_deref())?;
    let controller = match (&args.controller, &args.identity) {
        (Some(controller), None) => controller.clone(),
        (None, Some(identity)) => canic_host::signing_principal(identity, &args.signer.icp_bin)?,
        _ => return Err(Error::Invalid("select --identity or --controller".into())),
    };
    let dispatch = args
        .execute_at
        .map(|seconds| {
            seconds
                .checked_mul(1_000_000_000)
                .ok_or_else(|| Error::Invalid("dispatch timestamp overflow".into()))
        })
        .transpose()?;
    let next_apply = |digest: &str| {
        progress::next(
            command,
            digest,
            "apply",
            args.identity.as_deref(),
            config.config.policy.subnet_instance.as_deref(),
        )
    };
    let Some(slot) = args.canister.as_deref() else {
        if args.wasm.is_some() || args.target.is_some() {
            return Err(Error::Invalid("deployment requires a Canic fleet with Root and Wasm Store; select --canister or plan the whole fleet".into()));
        }
        let result = canic_host::plan_fleet(
            &state_dir,
            &config_path,
            &config,
            &controller,
            args.cycles,
            dispatch,
        )?;
        if !json {
            let (operation, mut text) = status::plan_preview(&result, &state_dir)?;
            if let Some(digest) = operation {
                text.push_str(&next_apply(digest));
            }
            return Ok(Output::Text(text));
        }
        let mut output = serde_json::to_value(result).map_err(|e| Error::Invalid(e.to_string()))?;
        output["state_dir"] = serde_json::json!(state_dir);
        return Ok(Output::Json(output));
    };
    let intent = slot_plan(args, &config, slot)?;
    let wasm = config.wasm_path(&config_path, slot, args.wasm.as_deref())?;
    let input = PlanInput {
        network: config.config.network.clone(),
        signer: controller,
        target: args.target.clone(),
        previous_module: args.previous_module.clone(),
        creation_cycles: args.cycles.unwrap_or(if args.target.is_some() {
            0
        } else {
            1_000_000_000_000
        }),
    };
    let (digest, plan) = match intent {
        SlotPlan::Configured => {
            canic_host::create_configured_plan(&state_dir, &wasm, input, &config, slot)
        }
        SlotPlan::Publication(publication) => canic_host::create_publication_plan(
            &state_dir,
            &wasm,
            &config,
            &input.signer,
            publication,
        ),
        SlotPlan::Store { root_module } => {
            canic_host::create_store_plan(&state_dir, &wasm, input, &config, slot, root_module)
        }
        SlotPlan::Managed {
            root_module,
            release,
        } => canic_host::create_managed_plan(
            &state_dir,
            &wasm,
            input,
            &config,
            slot,
            root_module,
            dispatch,
            release,
            args.install_args.as_deref(),
            args.upgrade_attempt,
            args.reserved_child.as_deref(),
        ),
    }?;
    if !json {
        let state = canic_host::status(&state_dir, &digest)?;
        let mut text = status::render(&state, &state_dir)?;
        text.push_str(&next_apply(&digest));
        return Ok(Output::Text(text));
    }
    Ok(Output::Json(
        serde_json::json!({"operation": digest, "plan": plan,"state_dir":state_dir}),
    ))
}
