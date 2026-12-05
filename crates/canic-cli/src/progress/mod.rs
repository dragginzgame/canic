//! Human command outcomes and explicit, shell-safe continuations.

pub(crate) mod startup;

#[cfg(test)]
mod tests;

use crate::args::FleetCommand;
use canic_host::{ApplyOutcome, BuiltCanister};
use ic_host_text::{Alignment, escape, plain_table};
use std::{
    fmt::Write as _,
    time::{SystemTime, UNIX_EPOCH},
};

pub(crate) fn quote(value: &str) -> String {
    if !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_/.:".contains(&b))
    {
        value.into()
    } else {
        format!("'{}'", value.replace('\'', "'\"'\"'"))
    }
}

pub(crate) fn next(
    command: &FleetCommand,
    digest: &str,
    action: &str,
    identity: Option<&str>,
    instance: Option<&str>,
) -> String {
    let mut parts = vec!["canic".into(), "fleet".into()];
    match command {
        FleetCommand::Bootstrap(_) => parts.push("bootstrap".into()),
        FleetCommand::Deploy(_) if action == "discard" => parts.push("placement".into()),
        FleetCommand::Placement(_) => parts.push("placement".into()),
        _ => {}
    }
    parts.extend([action.into(), quote(digest)]);
    if let Some(scope) = command.scope() {
        for (flag, value) in [
            ("--config", scope.selection.config.config.as_deref()),
            ("--state-dir", scope.state_dir.as_deref()),
        ] {
            if let Some(value) = value {
                parts.extend([flag.into(), quote(&value.to_string_lossy())]);
            }
        }
        for (flag, value) in [
            ("--app", scope.selection.app.as_deref()),
            ("--fleet", scope.selection.fleet.as_deref()),
            ("--subnet", scope.selection.subnet.as_deref().or(instance)),
        ] {
            if let Some(value) = value {
                parts.extend([flag.into(), quote(value)]);
            }
        }
    }
    let operator = match command {
        FleetCommand::Deploy(op) => Some(op),
        FleetCommand::Bootstrap(s) => Some(s.operator()),
        FleetCommand::Placement(s) => Some(s.operator()),
        _ => None,
    };
    if let Some(value) = operator.and_then(|op| op.local_routing_canister.as_ref()) {
        parts.extend(["--local-routing-canister".into(), quote(value)]);
    }
    if matches!(action, "apply" | "reconcile" | "discard") {
        parts.extend(["--identity".into(), quote(identity.unwrap_or("IDENTITY"))]);
        let signer = match command {
            FleetCommand::Plan(crate::args::PlanArgs { signer, .. })
            | FleetCommand::Apply { signer, .. }
            | FleetCommand::Reconcile { signer, .. } => Some(signer),
            _ => operator.map(|op| &op.signer),
        };
        if let Some(signer) = signer
            && signer.icp_bin != crate::args::default_signer()
        {
            parts.extend(["--icp-bin".into(), quote(&signer.icp_bin.to_string_lossy())]);
        }
    }
    format!("\nNext:\n{}\n", escape(&parts.join(" ")))
}

fn parenthesized_count(item: &BuiltCanister) -> Option<usize> {
    if item
        .canister_type
        .as_deref()
        .and_then(crate::topology::infrastructure_badge)
        .is_some()
    {
        Some(item.endpoint_count)
    } else {
        (item.canic_endpoint_count > 0).then_some(item.canic_endpoint_count)
    }
}

fn build_row(label: String, item: &BuiltCanister, mount_width: usize) -> [String; 7] {
    let total = item.endpoint_count;
    let endpoints = match parenthesized_count(item) {
        Some(count) => format!("{total} ({count:>mount_width$})"),
        None if mount_width > 0 => format!("{total}{:width$}", "", width = mount_width + 3),
        None => total.to_string(),
    };
    [
        label,
        item.version.clone(),
        item.wasm
            .file_name()
            .expect("built Wasm filename")
            .to_string_lossy()
            .into_owned(),
        wasm_size(item.artifact.bytes),
        endpoints,
        if item.modules.is_empty() {
            item.canister_type
                .as_deref()
                .and_then(crate::topology::infrastructure_badge)
                .map_or("-", |_| "n/a")
                .into()
        } else {
            item.modules.join(",")
        },
        format!(
            "{}.{:02} s",
            item.build_ms / 1000,
            item.build_ms % 1000 / 10
        ),
    ]
}

pub(crate) fn built(built: &[BuiltCanister], json: bool) -> crate::Output {
    use Alignment::{Left, Right};

    let mut ordered: Vec<_> = built.iter().collect();
    ordered.sort_by_key(|item| {
        let badge = item
            .canister_type
            .as_deref()
            .and_then(crate::topology::infrastructure_badge);
        (
            badge.is_none(),
            badge.unwrap_or(&item.canister),
            &item.canister,
        )
    });
    if json {
        return crate::Output::Json(serde_json::json!({"canisters": ordered}));
    }
    let mount_width = built
        .iter()
        .filter_map(parenthesized_count)
        .max()
        .map_or(0, |n| n.to_string().len());
    let rows: Vec<_> = ordered
        .iter()
        .map(|item| {
            let label = item
                .canister_type
                .as_deref()
                .and_then(crate::topology::infrastructure_badge)
                .unwrap_or(&item.canister);
            build_row(label.into(), item, mount_width)
        })
        .collect();
    let table = plain_table(
        &[
            "CANISTER", "VERSION", "WASM", "SIZE", "EPS", "MODS", "BUILD",
        ],
        &rows,
        &[Left, Left, Left, Right, Right, Left, Right],
    );
    let table = crate::topology::color_rows(
        table,
        2,
        ordered.iter().map(|item| {
            item.canister_type
                .as_deref()
                .and_then(crate::topology::infrastructure_badge)
                .and_then(crate::topology::badge_color)
        }),
        crate::args::ColorMode::Auto.stdout(),
    );
    crate::Output::Text(format!(
        "Built app canisters\n\n{table}\n\nNothing deployed.\n"
    ))
}

fn outcome(value: &ApplyOutcome, text: &mut String, now: Option<u128>) -> bool {
    match value {
        ApplyOutcome::Call { call } => {
            writeln!(
                text,
                "Application reply retained: {} ({} bytes).",
                call.operation,
                call.bytes.len()
            )
            .expect("String write");
            true
        }
        ApplyOutcome::Auth { auth } => {
            writeln!(
                text,
                "Auth {} reply retained; receiver readiness is not established.",
                if auth.revoked {
                    "revocation"
                } else {
                    "configuration"
                }
            )
            .expect("String write");
            true
        }
        ApplyOutcome::Removal { removal } => {
            writeln!(text, "Removal result retained: {} / {}\nPreserve this journal; restoration needs a separate plan after the original dispatch deadline.",
                escape(&removal.manifest.release.name), escape(&removal.manifest.release.version)).expect("String write");
            true
        }
        ApplyOutcome::StorePending {
            root,
            store_maintenance,
            ..
        } => {
            text.push_str(&format!("Root: {}\n", escape(root),));
            text.push_str(&crate::status::store::render(store_maintenance, now, false));
            false
        }
        ApplyOutcome::Publication { publication } => {
            let published = publication.status.as_ref().is_some_and(|s| s.published);
            text.push_str(&format!(
                "Store: {}\nPublication: {}\n",
                escape(&publication.store),
                if published {
                    "published; receipt retained"
                } else {
                    "incomplete; retained observation only"
                }
            ));
            published
        }
        ApplyOutcome::Fleet {
            coordinator,
            root,
            store,
            children,
            ..
        } => {
            if let Some(c) = coordinator {
                text.push_str(&format!(
                    "Coordinator installed: {} (controlled by operator)\n",
                    escape(&c.canister)
                ));
            }
            text.push_str(&format!("Root installed: {}\n", escape(&root.canister)));
            if let Some(store) = store {
                text.push_str(&format!(
                    "Store ready: {} (controlled by Root)\n",
                    escape(&store.canister)
                ));
            }
            let mut complete = true;
            for child in children {
                text.push_str(&format!("Application: {}\n", escape(&child.name)));
                complete &= outcome(&child.outcome, text, now);
            }
            complete
        }
        ApplyOutcome::Complete(receipt) => {
            text.push_str(&format!(
                "Canister installed: {}\nVerified completion receipt retained.\n",
                escape(&receipt.canister)
            ));
            true
        }
        ApplyOutcome::Pending { root, status, .. } => {
            text.push_str(&format!("Root: {}\nApplication: {:?}; completion not yet retained.\nResume this operation after dispatch to retain its outcome.\n", escape(root), status.phase));
            false
        }
        ApplyOutcome::UpgradePending {
            root,
            upgrade,
            maintenance,
            ..
        } => {
            text.push_str(&format!(
                "Root: {}\nUpgrade: {:?}; completion not yet retained.\n",
                escape(root),
                upgrade.phase
            ));
            if let Some(maintenance) = maintenance {
                text.push_str(&format!(
                    "Upgrade hook attempt {}: {:?}. ",
                    maintenance.attempt, maintenance.phase
                ));
            }
            if maintenance.as_ref().is_some_and(|m| {
                m.phase == canic_management_protocol::application::MaintenancePhase::Inspected
            }) {
                text.push_str(
                    "Root verified the reopened child and will finish the approved upgrade.",
                );
            } else {
                text.push_str(crate::status::management::upgrade_continuation(upgrade, false).1);
            }
            text.push('\n');
            false
        }
    }
}

pub(crate) fn applied(value: &ApplyOutcome, command: &FleetCommand) -> String {
    let (FleetCommand::Apply {
        digest, identity, ..
    }
    | FleetCommand::Reconcile {
        digest, identity, ..
    }) = command
    else {
        unreachable!("apply renderer")
    };
    let mut text = format!("Fleet operation {digest}\n\n");
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|time| time.as_nanos());
    let complete = outcome(value, &mut text, now);
    let action = match value {
        ApplyOutcome::StorePending {
            store_maintenance, ..
        } => crate::status::store::continuation(store_maintenance, now).0,
        ApplyOutcome::UpgradePending { upgrade, .. } => {
            crate::status::management::upgrade_continuation(upgrade, false).0
        }
        _ if complete => "status",
        _ => "apply",
    };
    text.push_str(&next(command, digest, action, Some(identity), None));
    text
}

pub(crate) fn wasm_size(bytes: usize) -> String {
    format!(
        "{:.2} KiB",
        f64::from(u32::try_from(bytes).expect("bounded Wasm size")) / 1024.0
    )
}
