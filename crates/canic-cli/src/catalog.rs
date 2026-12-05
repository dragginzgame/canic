//! Local declaration listings, independent of journals and live observations.
use crate::Output;
use canic_host::{FleetNetwork, Network, Result};
use ic_host_text::{Alignment, plain_table};
use std::path::Path;

pub(crate) fn app_canisters(path: &Path, app: Option<&str>, json: bool) -> Result<Output> {
    let config = canic_host::load_declarations(path)?;
    let (app, definition) = config.select_app(app)?;
    if json {
        return Ok(Output::Json(
            serde_json::json!({"scope":"local app definitions only", "config_path":path, "app":app, "canisters":definition.canisters}),
        ));
    }
    let table = app_canister_table(definition);
    Ok(Output::Text(format!("App: {app}\n\n{table}\n\n")))
}

fn app_canister_table(definition: &canic_host::AppConfig) -> String {
    let rows: Vec<_> = crate::topology::rows(
        definition
            .canisters
            .iter()
            .map(|(name, slot)| (name.as_str(), slot.parent.as_deref())),
    )
    .into_iter()
    .map(|(name, prefix)| {
        let item = &definition.canisters[name];
        [
            format!("{prefix}{name}"),
            crate::topology::type_label(item.canister_type.as_deref().unwrap_or("—")).into(),
            item.wasm
                .as_ref()
                .map_or_else(|| "—".into(), |path| path.display().to_string()),
        ]
    })
    .collect();
    let table = plain_table(
        &["CANISTER", "TYPE", "WASM INPUT"],
        &rows,
        &[Alignment::Left; 3],
    );
    crate::topology::color_rows(
        table,
        2,
        rows.iter().map(|r| crate::topology::badge_color(&r[1])),
        crate::args::ColorMode::Auto.stdout(),
    )
}

fn network_label(network: &FleetNetwork) -> String {
    match network {
        FleetNetwork::Bound(Network::Mainnet) => "ic / mainnet".into(),
        FleetNetwork::Unbound(_) => "local / unbound".into(),
        FleetNetwork::Bound(Network::Local { url, .. }) => format!("local / {url}"),
    }
}

pub(crate) fn app_show(path: &Path, app: Option<&str>, json: bool) -> Result<Output> {
    let config = canic_host::load_declarations(path)?;
    let (app, definition) = config.select_app(app)?;
    let fleets: Vec<_> = definition
        .fleets
        .iter()
        .map(|(name, fleet)| [name.clone(), network_label(&fleet.network)])
        .collect();
    if json {
        return Ok(Output::Json(serde_json::json!({
            "app": app, "config_path": path, "declared_canisters": definition.canisters.len(),
            "fleets": fleets.iter().map(|[name, network]| serde_json::json!({"fleet":name,"network":network})).collect::<Vec<_>>(),
            "canisters": definition.canisters,
        })));
    }
    let fleet_table = if fleets.is_empty() {
        "No fleets declared.".into()
    } else {
        plain_table(&["FLEET", "NETWORK"], &fleets, &[Alignment::Left; 2])
    };
    let canister_table = if definition.canisters.is_empty() {
        "No canister slots declared.".into()
    } else {
        app_canister_table(definition)
    };
    Ok(Output::Text(format!(
        "App: {app}\nConfig: {}\nFleets: {}  Slots: {}\n\n{fleet_table}\n\n{canister_table}\n",
        ic_host_text::escape(&path.to_string_lossy()),
        fleets.len(),
        definition.canisters.len()
    )))
}

pub(crate) fn fleet_show(
    path: &Path,
    app: Option<&str>,
    fleet: Option<&str>,
    json: bool,
) -> Result<Output> {
    let config = canic_host::load_fleet_declarations(path, app, fleet)?;
    let (app, definition) = config.select_app(app)?;
    let (fleet, declaration) = definition.fleet_declaration(fleet)?;
    if json {
        let mut view = serde_json::json!(declaration);
        if declaration.initial_subnet.is_some() {
            let base = config.select(Some(app), Some(fleet))?;
            for name in declaration.subnets.keys() {
                let selected = definition.select_subnet(&base, name)?;
                view["subnets"][name]["canisters"] = serde_json::json!(selected.config.canisters);
            }
        } else {
            view["canisters"] = serde_json::json!(definition.resolve_slots(declaration)?);
        }
        return Ok(Output::Json(
            serde_json::json!({"app":app,"fleet":fleet,"config":view,"config_path":path}),
        ));
    }
    if let Some(initial) = &declaration.initial_subnet {
        let base = config.select(Some(app), Some(fleet))?;
        let mut text = format!(
            "{app} / {fleet} · {}\n",
            network_label(&declaration.network)
        );
        if declaration.policy.coordinator.is_some() {
            text.push_str("\n[COORDINATOR] · fleet-wide\n");
        }
        for (name, group) in &declaration.routing_groups {
            let members: Vec<_> = declaration
                .subnets
                .iter()
                .filter(|(_, subnet)| subnet.template == group.template)
                .map(|(name, _)| name.as_str())
                .collect();
            text.push_str(&format!(
                "Routing group {name} · {} on {} (HRW)\n",
                group.service,
                members.join(", ")
            ));
        }
        for (name, instance) in &declaration.subnets {
            let selected = definition.select_subnet(&base, name)?;
            let initial = if name == initial { " · initial" } else { "" };
            let title = format!(
                "Declared subnet {name} · {} · {}{initial}",
                instance.template, instance.subnet
            );
            text.push('\n');
            text.push_str(&render_slots(
                &title,
                &selected.config.canisters,
                &instance.policy,
            ));
        }
        return Ok(Output::Text(text));
    }
    let slots = definition.resolve_slots(declaration)?;
    let frontend = declaration.local_frontend.as_ref().map_or_else(
        || "not configured".into(),
        |f| format!("http://localhost:{}/", f.port),
    );
    let standby = declaration.standby_pool.as_ref().map_or_else(
        || "not configured".into(),
        |p| {
            format!(
                "minimum {} spares · up to {} automatic creations · owner {} · expires at {} ns",
                p.min_available_spares, p.maximum_creations, p.root, p.expires_at_ns
            )
        },
    );
    let title = format!(
        "{app} / {fleet} · {}\nFrontend: {frontend}\nStandby pool: {standby}",
        network_label(&declaration.network)
    );
    let title = if declaration.policy.coordinator.is_some() {
        let subnet = slots
            .values()
            .find(|s| s.canister_type.as_deref() == Some("root"))
            .and_then(|root| root.subnet.as_deref())
            .unwrap_or("selected at creation");
        format!("{title}\n[COORDINATOR] · fleet-wide\nDeclared Root subnet: {subnet}")
    } else {
        title
    };
    Ok(Output::Text(render_slots(
        &title,
        &slots,
        &declaration.policy,
    )))
}

fn render_slots(
    title: &str,
    canisters: &std::collections::BTreeMap<String, canic_host::CanisterConfig>,
    policy: &canic_host::FleetPolicy,
) -> String {
    if canisters.is_empty() {
        return format!("{title}\n\nNo canisters defined.\n\n");
    }
    let top_ups: std::collections::BTreeMap<_, _> = policy
        .top_up_children
        .iter()
        .map(|rule| (rule.child.as_str(), rule))
        .collect();
    let rows: Vec<_> = crate::topology::rows(
        canisters
            .iter()
            .map(|(name, slot)| (name.as_str(), slot.parent.as_deref())),
    )
    .into_iter()
    .map(|(slot, prefix)| {
        let config = &canisters[slot];
        [
            format!("{prefix}{slot}"),
            crate::topology::type_label(config.canister_type.as_deref().unwrap_or("—")).into(),
            config.id.clone().unwrap_or_else(|| "—".into()),
            top_ups.get(slot).map_or_else(
                || "—".into(),
                |rule| {
                    format!(
                        "+{} below {}",
                        crate::status::compact_cycles(rule.amount_cycles),
                        crate::status::compact_cycles(rule.below_cycles)
                    )
                },
            ),
        ]
    })
    .collect();
    let table = plain_table(
        &["CANISTER", "TYPE", "PRINCIPAL", "PARENT TOP-UP (cycles)"],
        &rows,
        &[Alignment::Left; 4],
    );
    let table = crate::topology::color_rows(
        table,
        2,
        rows.iter().map(|r| crate::topology::badge_color(&r[1])),
        crate::args::ColorMode::Auto.stdout(),
    );
    format!("{title}\n\n{table}\n\n")
}

pub(crate) fn list(
    path: Option<&Path>,
    app: Option<&str>,
    apps_only: bool,
    json: bool,
) -> Result<Output> {
    let configs = if let Some(app) = app
        && path.is_none()
    {
        let path = canic_host::resolve_config_path(Path::new(""), None, Some(app))?;
        vec![canic_host::DiscoveredConfig {
            config: canic_host::load_declarations(&path)?,
            path,
        }]
    } else {
        canic_host::discover_configs(Path::new(""), path)?
    };
    if let Some(app) = app
        && !configs
            .iter()
            .any(|item| item.config.apps.contains_key(app))
    {
        let names = configs
            .iter()
            .flat_map(|item| item.config.apps.keys().cloned())
            .collect::<Vec<_>>()
            .join(", ");
        return Err(canic_host::Error::Invalid(format!(
            "unknown app {app}; select --app from: {names}"
        )));
    }
    let mut rows = Vec::new();
    let mut app_rows = Vec::new();
    let mut fleet_rows = Vec::new();
    for item in &configs {
        let config = &item.config;
        for (app_name, definition) in &config.apps {
            if app.is_some_and(|selected| selected != app_name) {
                continue;
            }
            let slots = definition.canisters.len();
            if apps_only {
                if json {
                    rows.push(serde_json::json!({"app":app_name, "fleets":definition.fleets.len(), "config_path":item.path}));
                } else {
                    app_rows.push([
                        app_name.clone(),
                        definition.fleets.len().to_string(),
                        slots.to_string(),
                        item.path.display().to_string(),
                    ]);
                }
            } else {
                for (fleet, definition) in &definition.fleets {
                    let (state, binding) = if matches!(definition.network, FleetNetwork::Unbound(_))
                    {
                        canic_host::local_fleet::status_with_network(&item.path, app_name, fleet)?
                    } else {
                        (
                            canic_host::local_fleet::status(&item.path, app_name, fleet)?,
                            None,
                        )
                    };
                    let binding = binding.map(FleetNetwork::Bound);
                    let network = binding.as_ref().unwrap_or(&definition.network);
                    let state = state.or_else(|| {
                        (matches!(definition.network, FleetNetwork::Unbound(_))
                            && definition.lifetime.is_none())
                        .then_some("not started")
                    });
                    if json {
                        rows.push(serde_json::json!({"app":app_name, "fleet":fleet, "network":network, "local_state":state, "declared_canisters":slots, "config_path":item.path}));
                    } else {
                        fleet_rows.push([
                            app_name.clone(),
                            fleet.clone(),
                            slots.to_string(),
                            network_label(network),
                            state.unwrap_or("—").to_owned(),
                            item.path.display().to_string(),
                        ]);
                    }
                }
            }
        }
    }
    if json {
        let paths: Vec<_> = configs.iter().map(|item| &item.path).collect();
        let path = if paths.len() == 1 {
            Some(paths[0])
        } else {
            None
        };
        let mut value = serde_json::json!({"scope":"local configuration only", "config_path":path, "config_paths":paths});
        value[if apps_only { "apps" } else { "fleets" }] = serde_json::json!(rows);
        Ok(Output::Json(value))
    } else {
        let rendered = if apps_only {
            plain_table(
                &["APP", "FLEETS", "SLOTS", "CONFIG"],
                &app_rows,
                &[
                    Alignment::Left,
                    Alignment::Right,
                    Alignment::Right,
                    Alignment::Left,
                ],
            )
        } else {
            plain_table(
                &["APP", "FLEET", "SLOTS", "NETWORK", "STATE", "CONFIG"],
                &fleet_rows,
                &[
                    Alignment::Left,
                    Alignment::Left,
                    Alignment::Right,
                    Alignment::Left,
                    Alignment::Left,
                    Alignment::Left,
                ],
            )
        };
        Ok(Output::Text(format!("{rendered}\n")))
    }
}
