//! Canic command line interface.

#![forbid(unsafe_code)]

#[cfg(test)]
mod tests;

mod application;
mod args;
mod artifacts;
mod auth;
mod catalog;
mod deployment;
mod fleet;
mod frontend;
mod inspection;
mod placements;
mod progress;
mod status;
mod subnet_comparison;
mod topology;
mod view;

#[cfg(test)]
use args::help_command;
use args::{
    AppCanisterCommand, AppCommand, ArtifactCommand, CanisterCommand, Cli, Commands, FleetCommand,
};
use canic_host::{Error, PlanInput};
use std::io::IsTerminal as _;
#[cfg(test)]
use std::path::PathBuf;

enum Output {
    Json(serde_json::Value),
    Text(String),
    Partial(Box<Output>),
}

fn error_text(error: &Error, json: bool) -> String {
    let message = error.to_string();
    if json {
        let kind = match error {
            Error::Invalid(_) => "invalid",
            Error::Blocked(_) => "blocked",
            Error::Supplier(_) => "supplier",
            Error::Encode(_) | Error::Decode(_) => "codec",
        };
        return serde_json::json!({"error":kind, "message":message}).to_string();
    }
    let mut lines = message.split('\n');
    let mut text = format!(
        "Error: {}",
        ic_host_text::escape(lines.next().unwrap_or_default())
    );
    for line in lines {
        text.push_str("\n  ");
        text.push_str(&ic_host_text::escape(line));
    }
    text
}

async fn run(cli: &Cli) -> canic_host::Result<Output> {
    let result = match &cli.command {
        Commands::Db(inspection::DbCommand::Inspect(options)) => {
            return inspection::run(options, cli.json).await;
        }
        Commands::App(AppCommand::Build {
            selection,
            canister,
        }) => {
            let built = canic_host::build_app(
                &selection.config.path(selection.app.as_deref())?,
                selection.app.as_deref(),
                canister.as_deref(),
            )?;
            if !cli.json {
                return Ok(Output::Text(progress::built(&built)));
            }
            Ok(serde_json::json!({"canisters":built}))
        }
        Commands::App(AppCommand::ExportWire { selection, out }) => {
            let path = canic_host::export_wire(
                &selection.config.path(selection.app.as_deref())?,
                selection.app.as_deref(),
                out,
            )?;
            if !cli.json {
                return Ok(Output::Text(format!(
                    "Generated TypeScript client in {}\n",
                    ic_host_text::escape(&path.to_string_lossy())
                )));
            }
            Ok(serde_json::json!({"directory":path}))
        }
        Commands::App(AppCommand::CheckWire { selection }) => {
            let baseline = canic_host::check_wire(
                &selection.config.path(selection.app.as_deref())?,
                selection.app.as_deref(),
            )?;
            if !cli.json {
                return Ok(Output::Text(format!(
                    "Wire schemas and Wasm exports match {}\n",
                    baseline.display()
                )));
            }
            Ok(serde_json::json!({"baseline": baseline}))
        }
        Commands::App(AppCommand::Canister(command)) => match command {
            AppCanisterCommand::List { selection } => {
                return catalog::app_canisters(
                    &selection.config.path(selection.app.as_deref())?,
                    selection.app.as_deref(),
                    cli.json,
                );
            }
            AppCanisterCommand::Add {
                name,
                selection,
                canister_type,
                parent,
                wasm,
                manifest,
                package,
                features,
                client,
            } => {
                let path = selection.config.path(selection.app.as_deref())?;
                let declaration = canic_host::load_config(&path)?;
                let (app, _) = declaration.select_app(selection.app.as_deref())?;
                let config = canic_host::add_app_canister(
                    &path,
                    app,
                    name,
                    canic_host::CanisterDefinition {
                        canister_type: canister_type.clone(),
                        parent: parent.clone(),
                        wasm: wasm.clone(),
                        build: manifest.as_ref().zip(package.as_ref()).map(
                            |(manifest, package)| canic_host::BuildInput {
                                candid_exports: Default::default(),
                                manifest: manifest.clone(),
                                package: package.clone(),
                                features: features.clone(),
                                client: client.clone(),
                            },
                        ),
                    },
                )?;
                if !cli.json {
                    return Ok(Output::Text(format!(
                        "Defined app canister {name}\nApp: {}\nConfig: {}\nShared by all app fleets. Local files only; nothing deployed.\n",
                        app,
                        ic_host_text::escape(&path.to_string_lossy()),
                    )));
                }
                Ok(serde_json::json!({"config_path":path,"configuration":config,"deployed":false}))
            }
        },
        Commands::App(AppCommand::Show { selection }) => {
            return catalog::app_show(
                &selection.config.path(selection.app.as_deref())?,
                selection.app.as_deref(),
                cli.json,
            );
        }
        Commands::App(AppCommand::List { config }) => {
            return catalog::list(config.config.as_deref(), None, true, cli.json);
        }
        Commands::App(AppCommand::Init {
            name,
            config,
            source,
            canic_source,
        }) => {
            if let Some(source) = source {
                let default_source = args::checkout();
                let canic_source = canic_source.as_deref().or(default_source.as_deref()).ok_or_else(|| canic_host::Error::Invalid("generating a source workspace requires --canic-source pointing to a matching Canic checkout".into()))?;
                let path = canic_host::init_workspace_app(
                    std::path::Path::new(""),
                    name,
                    None,
                    Some((source, canic_source)),
                )?;
                if !cli.json {
                    return Ok(Output::Text(format!(
                        "Initialized app {name}\nConfig: {}\n\nRoot\n├─ Wasm Store\n└─ Application\n\nEdit starter-app/src/lib.rs, then run `canic app build --canister app` from the new directory.\n",
                        ic_host_text::escape(&path.to_string_lossy()),
                    )));
                }
                return Ok(Output::Json(
                    serde_json::json!({"config_path":path,"configuration":canic_host::load_config(&path)?,"source":source,"deployed":false}),
                ));
            }
            let path = canic_host::init_workspace_app(
                std::path::Path::new(""),
                name,
                config.config.as_deref(),
                None,
            )?;
            if !cli.json {
                return Ok(Output::Text(format!(
                    "Initialized app {name}\nConfig: {}\nNo canisters defined yet. Use app canister add.\nLocal files only; nothing deployed or funded.\n",
                    ic_host_text::escape(&path.to_string_lossy()),
                )));
            }
            Ok(
                serde_json::json!({"config_path":path,"configuration":canic_host::load_declarations(&path)?,"deployed":false}),
            )
        }

        Commands::Artifact(command) => match command {
            ArtifactCommand::Build {
                manifest,
                package,
                features,
                output,
            } => Ok(serde_json::json!(canic_host::build_report(
                manifest,
                package,
                features,
                output.as_deref()
            )?)),
            ArtifactCommand::Endpoints { wasm } => {
                let endpoints = canic_host::endpoints(wasm)?;
                if !cli.json {
                    let rows: Vec<_> = endpoints
                        .iter()
                        .map(|e| {
                            [
                                e.name.as_str(),
                                e.mode,
                                e.argument.as_deref().unwrap_or("—"),
                                e.reply.as_deref().unwrap_or("—"),
                            ]
                        })
                        .collect();
                    let table = ic_host_text::plain_table(
                        &["ENDPOINT", "MODE", "ARGUMENT", "REPLY"],
                        &rows,
                        &[ic_host_text::Alignment::Left; 4],
                    );
                    let mut text = format!("{} endpoints\n\n{table}\n", endpoints.len());
                    if endpoints.iter().any(|e| e.argument.is_none()) {
                        text.push_str("\n— Signature unavailable in this Wasm.\n");
                    }
                    return Ok(Output::Text(text));
                }
                Ok(serde_json::json!({"endpoints": endpoints}))
            }
            ArtifactCommand::Inspect { wasm } => Ok(serde_json::json!(canic_host::inspect(wasm)?)),
        },
        Commands::Fleet(command) => return run_fleet(cli, command).await,
        Commands::Wallet {
            principal,
            address_only,
        } => {
            if *address_only {
                Ok(
                    serde_json::json!({"network":"ic / mainnet", "icp_address":canic_host::wallet_address(principal)?}),
                )
            } else {
                Ok(serde_json::json!(canic_host::wallet(principal).await?))
            }
        }
    };
    result.map(Output::Json)
}

async fn run_fleet(cli: &Cli, command: &FleetCommand) -> canic_host::Result<Output> {
    let result = match command {
        FleetCommand::Deploy(_) | FleetCommand::Bootstrap(_) | FleetCommand::Placement(_) => {
            return deployment::run(command, cli.json).await;
        }
        FleetCommand::Call(args) => return application::run(args).await.map(Output::Json),
        FleetCommand::Auth(command) => return auth::run(command, cli.json),
        FleetCommand::Artifact(command) => return artifacts::run(command, cli.json),
        FleetCommand::CompareSubnets {
            selection,
            left,
            right,
        } => {
            let (_, _, selected) = selection.resolve()?;
            let report = canic_host::subnet_comparison::observe(&selected, left, right).await?;
            return Ok(subnet_comparison::output(&report, cli.json));
        }
        FleetCommand::Placements { selection } => {
            let (_, _, selected) = selection.resolve()?;
            let report = canic_host::placements::observe(&selected).await?;
            return Ok(placements::output(&report, cli.json));
        }
        FleetCommand::Canister(command) => match command {
            CanisterCommand::Bind {
                name,
                id,
                selection,
            } => {
                let (path, _, scope) = selection.resolve()?;
                let selected = canic_host::bind_canister(
                    &path,
                    &scope.app,
                    &scope.fleet,
                    name,
                    canic_host::CanisterBinding { id: id.clone() },
                )?;
                if !cli.json {
                    return Ok(Output::Text(format!(
                        "Bound canister slot {name}\nApp: {}\nFleet: {}\nConfig: {}\nConfigured ID: {}\nObservation declaration only; no canister or journal created. Existence and control are not verified.\n",
                        selected.app,
                        selected.fleet,
                        ic_host_text::escape(&path.to_string_lossy()),
                        selected.config.canisters[name]
                            .id
                            .as_deref()
                            .unwrap_or("unset"),
                    )));
                }
                Ok(
                    serde_json::json!({"config_path":path,"configuration":selected,"deployed":false}),
                )
            }
            CanisterCommand::PlanSnapshotReaders { name, selection } => {
                let (path, _, fleet) = selection.resolve()?;
                Ok(serde_json::json!(
                    fleet.snapshot_readers(&fleet.journal_path(&path), name)?
                ))
            }
            CanisterCommand::PlanFunding {
                name,
                budget_cycles,
                expires_at_ns,
                selection,
            } => {
                let (_, _, fleet) = selection.resolve()?;
                let approval = fleet
                    .config
                    .child_funding(name, *budget_cycles, *expires_at_ns)?;
                Ok(serde_json::json!(approval))
            }
            CanisterCommand::List { selection } => {
                return catalog::canisters(
                    &selection.config.path(selection.app.as_deref())?,
                    selection.app.as_deref(),
                    selection.fleet.as_deref(),
                    cli.json,
                );
            }
        },
        FleetCommand::Init {
            name,
            app,
            config,
            network,
        } => {
            let path = config.path(app.as_deref())?;
            let declaration = canic_host::load_config(&path)?;
            let (app, _) = declaration.select_app(app.as_deref())?;
            if network.is_managed_local() {
                canic_host::init_local_fleet(&path, app, name)?;
                let result = serde_json::json!({"app":app,"fleet":name,"config_path":path,"state":"not started","deployed":false});
                return Ok(if cli.json {
                    Output::Json(result)
                } else {
                    Output::Text(format!("Initialized local fleet {app}/{name}\n"))
                });
            }
            let selected =
                canic_host::init_fleet(&path, app, name, network.clone().into_network()?)?;
            if !cli.json {
                return Ok(Output::Text(format!(
                    "Initialized fleet {name}\nApp: {app}\nConfig: {}\nUsing shared app definitions with no existing ID bindings. Nothing deployed or funded.\n",
                    ic_host_text::escape(&path.to_string_lossy()),
                )));
            }
            Ok(serde_json::json!({"config_path":path,"configuration":selected,"deployed":false}))
        }
        FleetCommand::LocalRuntime { selection } => {
            let path = selection.config.path(selection.app.as_deref())?;
            canic_host::local_fleet::serve(
                &path,
                selection.app.as_deref(),
                selection.fleet.as_deref(),
            )
            .await?;
            Ok(serde_json::Value::Null)
        }
        FleetCommand::Start {
            verbose,
            selection,
            signer,
            open,
        } => {
            return progress::startup::run(selection, signer, cli.json, *open, *verbose).await;
        }
        FleetCommand::Stop { selection } => {
            let path = selection.config.path(selection.app.as_deref())?;
            let result = canic_host::local_fleet::set_running(
                &path,
                selection.app.as_deref(),
                selection.fleet.as_deref(),
                false,
            )?;
            if !cli.json {
                return Ok(Output::Text(format!(
                    "{}/{} {}\n",
                    result.app, result.fleet, result.state
                )));
            }
            Ok(serde_json::json!(result))
        }
        FleetCommand::List { config, app } => {
            return catalog::list(config.config.as_deref(), app.as_deref(), false, cli.json);
        }
        FleetCommand::Plan {
            canister,
            wasm,
            controller,
            identity,
            signer,
            target,
            previous_module,
            root_module,
            install_args,
            reserved_child,
            upgrade_attempt,
            publication,
            execute_at,
            cycles,
            scope,
        } => {
            let (config_path, selected, state_dir) = scope.resolve()?;
            let config = &selected;
            let controller = match (controller, identity) {
                (Some(controller), None) => controller.clone(),
                (None, Some(identity)) => canic_host::signing_principal(identity, &signer.icp_bin)?,
                _ => return Err(Error::Invalid("select --identity or --controller".into())),
            };
            let dispatch = execute_at
                .map(|seconds| {
                    seconds
                        .checked_mul(1_000_000_000)
                        .ok_or_else(|| Error::Invalid("dispatch timestamp overflow".into()))
                })
                .transpose()?;
            if canister.is_none() && wasm.is_none() && target.is_none() {
                if root_module.is_some() {
                    return Err(Error::Invalid(
                        "whole-fleet planning uses the configured Root".into(),
                    ));
                }
                let result = canic_host::plan_fleet(
                    &state_dir,
                    &config_path,
                    config,
                    &controller,
                    *cycles,
                    dispatch,
                )?;
                if !cli.json {
                    let (operation, mut text) = status::plan_preview(&result, &state_dir)?;
                    if let Some(digest) = operation {
                        text.push_str(&progress::next(
                            command,
                            digest,
                            "apply",
                            identity.as_deref(),
                        ));
                    }
                    return Ok(Output::Text(text));
                }
                let offline = matches!(
                    result,
                    canic_host::FleetPlanning::ShardPool { .. }
                        | canic_host::FleetPlanning::PlacementPools { .. }
                );
                let mut output =
                    serde_json::to_value(result).map_err(|e| Error::Invalid(e.to_string()))?;
                if !offline {
                    output["state_dir"] = serde_json::json!(state_dir);
                }
                return Ok(Output::Json(output));
            }
            if execute_at.is_some() && root_module.is_none() {
                return Err(Error::Invalid(
                    "--execute-at requires a whole-fleet plan or --root-module".into(),
                ));
            }
            let input = PlanInput {
                network: config.config.network.clone(),
                signer: controller,
                target: target.clone(),
                previous_module: previous_module.clone(),
                creation_cycles: cycles.unwrap_or(if target.is_some() {
                    0
                } else {
                    1_000_000_000_000
                }),
            };
            let (digest, plan) = if let Some(canister) = canister {
                let wasm = config.wasm_path(&config_path, canister, wasm.as_deref())?;
                if let Some(version) = &publication.publish_version {
                    canic_host::create_publication_plan(
                        &state_dir,
                        &wasm,
                        config,
                        &input.signer,
                        canic_host::PublicationInput {
                            canister: canister.clone(),
                            store: publication.store.clone().expect("Clap publication Store"),
                            version: version.clone(),
                            root_module: root_module.clone().expect("Clap publication Root module"),
                            store_module: publication
                                .store_module
                                .clone()
                                .expect("Clap publication Store module"),
                        },
                    )?
                } else if let Some(root_module) = root_module {
                    if config
                        .config
                        .canisters
                        .get(canister)
                        .is_some_and(|slot| slot.canister_type.as_deref() == Some("wasm-store"))
                    {
                        if execute_at.is_some() || publication.release.is_some() {
                            return Err(Error::Invalid("Store bootstrap accepts neither an application release nor a child dispatch schedule".into()));
                        }
                        canic_host::create_store_plan(
                            &state_dir,
                            &wasm,
                            input,
                            config,
                            canister,
                            root_module,
                        )?
                    } else {
                        let execute_at = execute_at
                            .map(|seconds| {
                                seconds.checked_mul(1_000_000_000).ok_or_else(|| {
                                    Error::Invalid("dispatch timestamp overflow".into())
                                })
                            })
                            .transpose()?;
                        canic_host::create_managed_plan(
                            &state_dir,
                            &wasm,
                            input,
                            config,
                            canister,
                            root_module,
                            execute_at,
                            publication.release.as_deref().ok_or_else(|| Error::Invalid("managed child creation and upgrade require --release with a completed Wasm Store publication".into()))?,
                            install_args.as_deref(),
                            *upgrade_attempt,
                            reserved_child.as_deref(),
                        )?
                    }
                } else {
                    canic_host::create_configured_plan(&state_dir, &wasm, input, config, canister)?
                }
            } else {
                return Err(Error::Invalid("deployment requires a Canic fleet with Root and Wasm Store; select --canister or plan the whole fleet".into()));
            };
            if !cli.json {
                let state = canic_host::status(&state_dir, &digest)?;
                let mut text = status::render(&state, &state_dir)?;
                text.push_str(&progress::next(
                    command,
                    &digest,
                    "apply",
                    identity.as_deref(),
                ));
                return Ok(Output::Text(text));
            }
            Ok(serde_json::json!({"operation": digest, "plan": plan,"state_dir":state_dir}))
        }
        FleetCommand::Apply {
            digest,
            identity,
            signer,
            scope,
        } => {
            let state_dir = scope.operation_dir(digest)?;
            let outcome = canic_host::apply(&state_dir, digest, identity, &signer.icp_bin).await?;
            if !cli.json {
                return Ok(Output::Text(progress::applied(&outcome, command)));
            }
            Ok(serde_json::json!(outcome))
        }
        FleetCommand::Reconcile {
            digest,
            identity,
            signer,
            scope,
        } => {
            let state_dir = scope.operation_dir(digest)?;
            let outcome =
                canic_host::reconcile(&state_dir, digest, identity, &signer.icp_bin).await?;
            if !cli.json {
                return Ok(Output::Text(progress::applied(&outcome, command)));
            }
            Ok(serde_json::json!(outcome))
        }
        FleetCommand::Cancel { digest, scope } => {
            let state_dir = scope.operation_dir(digest)?;
            let cancelled = canic_host::cancel_fleet_plan(&state_dir, digest)?;
            if !cli.json {
                return Ok(Output::Text(format!(
                    "Cancelled unsubmitted fleet approval {digest}\nEvidence retained. Plan again to review a new approval.\n"
                )));
            }
            Ok(serde_json::json!(cancelled))
        }
        FleetCommand::Status {
            digest: Some(digest),
            scope,
            ..
        } => {
            let (_, selected, state_dir, _) = scope.resolve_status()?;
            if let Some(selected) = selected {
                selected.check_operation(&state_dir, digest)?;
            }
            let state = canic_host::status(&state_dir, digest)?;
            if !cli.json {
                return status::render(&state, &state_dir).map(Output::Text);
            }
            Ok(serde_json::json!(state))
        }
        FleetCommand::View { report, port, open } => {
            view::serve(report, *port, *open)?;
            Ok(serde_json::json!({"viewer": "stopped"}))
        }
        FleetCommand::Adopt {
            selection,
            principals,
            file,
            identity,
            previous_root,
            source_identity,
            signer,
        } => {
            let path = selection.config.path(selection.app.as_deref())?;
            let fleet = canic_host::load_config(&path)?
                .select(selection.app.as_deref(), selection.fleet.as_deref())?;
            let values = if let Some(file) = file {
                std::fs::read_to_string(file)
                    .map_err(|e| Error::Invalid(format!("cannot read {}: {e}", file.display())))?
                    .lines()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            } else {
                principals.clone()
            };
            if values.is_empty() {
                return Err(Error::Invalid(
                    "adoption requires at least one principal".into(),
                ));
            }
            let results = canic_host::adoption::adopt(
                &fleet,
                &fleet.journal_path(&path),
                &values,
                previous_root.as_deref(),
                identity.as_deref(),
                source_identity.as_deref(),
                &signer.icp_bin,
            )
            .await?;
            let partial = results.iter().any(|r| r.error.is_some());
            let output = if cli.json {
                Output::Json(serde_json::json!(results))
            } else {
                let rows = results
                    .into_iter()
                    .map(|r| {
                        let state = match (r.state, r.error) {
                            (_, Some(error)) => error,
                            (
                                Some(canic::sharding::standby::Asset::Quarantined(_, deadline)),
                                _,
                            ) => format!(
                                "quarantined until {} · rerun to admit",
                                status::utc(deadline)
                            ),
                            (Some(canic::sharding::standby::Asset::Available(..)), _) => {
                                "ready".into()
                            }
                            (Some(other), _) => format!("{other:?}"),
                            (None, None) => "unknown".into(),
                        };
                        [r.principal, state]
                    })
                    .collect::<Vec<_>>();
                Output::Text(format!(
                    "{}\n",
                    ic_host_text::plain_table(
                        &["PRINCIPAL", "RESULT"],
                        &rows,
                        &[ic_host_text::Alignment::Left; 2]
                    )
                ))
            };
            return Ok(if partial {
                Output::Partial(Box::new(output))
            } else {
                output
            });
        }
        FleetCommand::StandbyPool {
            selection,
            identity,
        } => {
            let path = selection.config.path(selection.app.as_deref())?;
            let (fleet, _) = canic_host::local_fleet::select_for_status(
                &path,
                selection.app.as_deref(),
                selection.fleet.as_deref(),
            )?;
            let rows = canic_host::fleet_standby_pool(&fleet, &fleet.journal_path(&path), identity)
                .await?;
            if cli.json {
                return Ok(Output::Json(serde_json::json!(rows)));
            }
            if rows.is_empty() {
                return Ok(Output::Text("Standby inventory is empty.\n".into()));
            }
            let table = rows
                .into_iter()
                .map(|r| {
                    [
                        r.principal.unwrap_or_else(|| "pending".into()),
                        r.source,
                        r.state,
                    ]
                })
                .collect::<Vec<_>>();
            return Ok(Output::Text(format!(
                "{}\n",
                ic_host_text::plain_table(
                    &["PRINCIPAL", "SOURCE", "STATE"],
                    &table,
                    &[ic_host_text::Alignment::Left; 3]
                )
            )));
        }
        FleetCommand::Show { selection } => {
            return catalog::fleet_show(
                &selection.config.path(selection.app.as_deref())?,
                selection.app.as_deref(),
                selection.fleet.as_deref(),
                cli.json,
            );
        }
        FleetCommand::Status {
            digest: None,
            app_port,
            canister,
            wasm,
            identity,
            color,
            details,
            html,
            open,
            link,
            serve,
            port,
            manager,
            wallet,
            watch,
            scope,
        } => {
            let (config_path, configuration, state_dir, discrepancy) = scope.resolve_status()?;
            let session = canic_host::InspectionSession::new(identity.as_deref())?;
            let collect = || async {
                let mut snapshot = fleet::collect(
                    &config_path,
                    &state_dir,
                    manager,
                    identity.as_ref().map(|_| &session),
                    wallet.as_deref(),
                    configuration.as_ref(),
                )
                .await?;
                snapshot.placement_warning.clone_from(&discrepancy);
                Ok(snapshot)
            };
            let snapshot = collect().await?;
            if let Some(id) = canister {
                return fleet::inspect(
                    &snapshot,
                    &config_path,
                    id,
                    &session,
                    wasm.as_deref(),
                    cli.json,
                )
                .await;
            }
            if *watch {
                fleet::publish(
                    &config_path,
                    &snapshot,
                    html.as_deref(),
                    fleet::ReportViewer::default(),
                    link,
                )?;
                fleet::watch(collect, link, &snapshot, *port, *open).await?;
                return Ok(Output::Json(serde_json::json!({"viewer":"stopped"})));
            }
            fleet::publish(
                &config_path,
                &snapshot,
                html.as_deref(),
                fleet::ReportViewer {
                    open: *open,
                    serve: *serve,
                    port: *port,
                    app_port: *app_port,
                },
                link,
            )?;
            if !cli.json {
                let color = color.enabled(
                    std::io::stdout().is_terminal(),
                    std::env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty()),
                    std::env::var_os("TERM").is_some_and(|value| value == "dumb"),
                );
                return Ok(Output::Text(fleet::terminal(
                    &snapshot, link, *details, color,
                )));
            }
            Ok(serde_json::json!(snapshot))
        }
    };
    result.map(Output::Json)
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> std::process::ExitCode {
    let cli = args::parse_cli(std::env::args_os().collect()).unwrap_or_else(|error| error.exit());
    let result = run(&cli).await;
    let (result, success) = match result {
        Ok(Output::Partial(value)) => (Ok(*value), std::process::ExitCode::FAILURE),
        other => (other, std::process::ExitCode::SUCCESS),
    };
    match result {
        Ok(Output::Text(value)) => {
            print!("{value}");
            success
        }
        Ok(Output::Json(value)) => {
            if cli.json {
                println!("{value}");
            } else {
                println!("{value:#}");
            }
            success
        }
        Ok(Output::Partial(_)) => unreachable!("partial output is unwrapped once"),
        Err(error) => {
            eprintln!("{}", error_text(&error, cli.json));
            std::process::ExitCode::FAILURE
        }
    }
}
