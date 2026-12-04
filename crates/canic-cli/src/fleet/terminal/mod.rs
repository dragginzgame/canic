#[cfg(test)]
mod tests;

mod inventory;
mod metrics;

use super::labels;
use canic_host::Fleet;
use ic_host_text::escape;
use std::{collections::BTreeMap, fmt::Write as _};

fn paint(value: &str, style: &str, color: bool) -> String {
    let value = escape(value);
    if color {
        format!("\x1b[{style}m{value}\x1b[0m")
    } else {
        value.into_owned()
    }
}

pub(crate) fn render(
    snapshot: &Fleet,
    links: &[crate::args::RouteLink],
    details: bool,
    color: bool,
) -> String {
    let index = super::ReportIndex::new(snapshot);
    let mut output = if let Some(config) = &snapshot.configuration {
        format!(
            "{} / {} · {}\n",
            paint(&config.app, "1", color),
            escape(&config.fleet),
            escape(&super::configured_network(config))
        )
    } else {
        "Canic fleet\n".into()
    };
    if !snapshot.subnets.is_empty() {
        if let Some(port) = snapshot
            .configuration
            .as_ref()
            .and_then(|f| f.frontend_port)
        {
            writeln!(
                output,
                "Frontend: http://localhost:{port}/ · {}",
                super::frontend_state(snapshot)
            )
            .expect("String write");
        }
        output.push_str(&super::subnet_summary(snapshot));
        write_wallet(&mut output, snapshot);
        return output;
    }
    if let Some(config) = &snapshot.configuration {
        if let Some(instance) = &config.config.policy.subnet_instance {
            writeln!(output, "Subnet instance: {}", escape(instance)).expect("String write");
        }
        if let Some(stages) = &snapshot.stages {
            writeln!(
                output,
                "Bootstrap: {} · Placement: {}",
                stages.bootstrap, stages.placement
            )
            .expect("String write");
            if !stages.expired_growth.is_empty() {
                writeln!(
                    output,
                    "Expired growth grants: {}",
                    escape(&stages.expired_growth.join(", "))
                )
                .expect("String write");
            }
            for subnet in stages
                .subnets
                .iter()
                .filter(|_| config.config.policy.subnet_instance.is_none())
            {
                writeln!(
                    output,
                    "Subnet {}{} · Root {} · Store {} · enrollment {}",
                    subnet
                        .instance
                        .as_ref()
                        .map_or_else(String::new, |n| format!("{} · ", escape(n))),
                    escape(&subnet.subnet),
                    escape(subnet.root.as_deref().unwrap_or("pending")),
                    escape(subnet.store.as_deref().unwrap_or("pending")),
                    if subnet.enrolled {
                        "complete"
                    } else {
                        "pending"
                    }
                )
                .expect("String write");
            }
        }
        if let Some(port) = config.frontend_port {
            writeln!(
                output,
                "Frontend: http://localhost:{port}/ · {}",
                super::frontend_state(snapshot)
            )
            .expect("String write");
        } else {
            output.push_str("Frontend: not configured\n");
        }
        writeln!(output, "Standby pool: {}", super::spare_summary(snapshot)).expect("String write");
        if details && let Some(policy) = &config.config.standby_pool {
            writeln!(
                output,
                "  Configured owner {} · creation allowance {} · expires at {} Unix ns",
                escape(&policy.root),
                policy.maximum_creations,
                policy.expires_at_ns
            )
            .expect("String write");
        }
        if let Some(warning) = &snapshot.placement_warning {
            writeln!(output, "Placement: {}", escape(warning)).expect("String write");
        }
        if config.config.canisters.is_empty() {
            output.push_str("No canisters declared yet.\n");
        }
        for slot in config.config.canisters.keys() {
            if !snapshot.canisters.iter().any(|target| {
                config.config.network.binding_id().ok().as_deref() == Some(&target.network_id)
                    && index.slot_state(slot).identity() == Some(target.canister.as_str())
            }) {
                writeln!(
                    output,
                    "  {}: {}",
                    escape(slot),
                    escape(&index.slot_status(slot))
                )
                .expect("writing to String");
            }
        }
    } else {
        writeln!(output, "Standby pool: {}", super::spare_summary(snapshot)).expect("String write");
    }
    let mut networks = BTreeMap::<_, Vec<_>>::new();
    for canister in &snapshot.canisters {
        networks
            .entry(&canister.network_id)
            .or_default()
            .push(canister);
    }
    // Local display numbers keep equal URLs with different trust roots separate.
    let network_numbers: BTreeMap<_, _> = snapshot
        .canisters
        .iter()
        .map(|item| &item.network_id)
        .chain(snapshot.operations.iter().map(|item| &item.network_id))
        .chain(snapshot.managers.iter().map(|item| &item.network_id))
        .chain(snapshot.stores.iter().map(|item| &item.network_id))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .enumerate()
        .map(|(index, id)| (id, index + 1))
        .collect();
    for (network_id, canisters) in networks {
        if snapshot.configuration.as_ref().is_none_or(|config| {
            network_numbers.len() != 1
                || config.config.network.binding_id().ok().as_deref() != Some(network_id)
        }) {
            writeln!(
                output,
                "\nNetwork #{}: {}",
                network_numbers[network_id],
                escape(&canisters[0].network),
            )
            .expect("writing to String");
        } else {
            output.push('\n');
        }
        if details {
            writeln!(
                output,
                "Network identity (diagnostic): {}",
                escape(network_id)
            )
            .expect("writing to String");
        }
        output.push_str(&inventory::render(
            snapshot, &index, &canisters, links, details, color,
        ));
    }
    if snapshot.canisters.is_empty() {
        output.push_str("\nNo known canisters.\n");
    }
    if details {
        writeln!(output, "\nSnapshot: {} Unix seconds. Read-only sampled observations.\nCode/control verification does not establish readiness, running status or canister cycles.\nTree and explicit types are declared; fallback types come from manager reports or routes. Controller relationships are observed separately.", snapshot.finished_at_ns / 1_000_000_000).expect("writing to String");
    }
    let mut reports = BTreeMap::new();
    for manager in &snapshot.managers {
        reports
            .entry((&manager.network_id, &manager.manager))
            .or_insert_with(Vec::new)
            .push(manager);
    }
    for ((network, owner), mut entries) in reports {
        entries.sort_by_key(|entry| entry.slot);
        let name = index.name(network, owner).unwrap_or_else(|| owner.clone());
        write!(
            output,
            "\n{} report (uncertified) · {}",
            index.manager_kind(entries[0]),
            escape(&name)
        )
        .expect("String write");
        if network_numbers.len() > 1 {
            write!(output, " (network #{})", network_numbers[network]).expect("String write");
        }
        output.push('\n');
        let rows: Vec<_> = entries
            .iter()
            .map(|entry| {
                [
                    super::slot_number(entry).to_string(),
                    index.child_identity(entry).unwrap_or_else(|| "—".into()),
                    entry
                        .reported
                        .as_ref()
                        .map_or_else(|| "UNKNOWN".into(), |status| format!("{:?}", status.phase)),
                ]
            })
            .collect();
        use ic_host_text::{Alignment, plain_table};
        writeln!(
            output,
            "{}",
            plain_table(
                &["SLOT", "CHILD", "CREATION"],
                &rows,
                &[Alignment::Right, Alignment::Left, Alignment::Left]
            )
        )
        .expect("String write");
        for manager in entries {
            let notes = manager_notes(manager, details);
            if !notes.is_empty() {
                writeln!(output, "Slot {}", super::slot_number(manager)).expect("String write");
                output.push_str(&notes);
            }
        }
    }
    if details {
        output.push_str(&metrics::render(snapshot, &index));
    }
    for report in &snapshot.stores {
        let name = index
            .name(&report.network_id, &report.store)
            .unwrap_or_else(|| report.store.clone());
        write!(
            output,
            "\nStore maintenance (uncertified): {}",
            escape(&name)
        )
        .expect("String write");
        if network_numbers.len() > 1 {
            write!(
                output,
                " (network #{})",
                network_numbers[&report.network_id]
            )
            .expect("String write");
        }
        writeln!(output, " — {}", super::stores::summary(report)).expect("String write");
        if let Some(failure) = report.reported.as_ref().and_then(|s| s.failure.as_ref()) {
            writeln!(output, "  Failure: {failure:?}").expect("String write");
        }
        if let Some(error) = &report.observation_error {
            writeln!(output, "  Observation: {}", escape(error)).expect("String write");
        }
        if details {
            for (label, value) in super::stores::details(report) {
                writeln!(output, "  {label}: {}", escape(&value)).expect("String write");
            }
            output.push_str("  Retained maintenance evidence does not establish current Store admission or readiness.\n");
        }
    }
    write_wallet(&mut output, snapshot);
    if !links.is_empty() {
        output.push_str("\nDeclared routes (not verified on-chain):\n");
        for link in links {
            writeln!(output, "  {}:{}", escape(&link.entry), escape(&link.worker))
                .expect("writing to String");
        }
    }
    let receipts = snapshot
        .operations
        .iter()
        .filter(|operation| operation.receipt_retained)
        .count();
    writeln!(
        output,
        "\n{} canisters · {receipts} retained receipts",
        snapshot.canisters.len()
    )
    .expect("writing to String");
    for operation in snapshot
        .operations
        .iter()
        .filter(|operation| !operation.receipt_retained)
    {
        writeln!(
            output,
            "  No terminal receipt: {}\n    Network #{}; target: {}; approval {}",
            escape(&operation.operation),
            network_numbers[&operation.network_id],
            escape(operation.canister.as_deref().unwrap_or("unresolved")),
            if operation.approval_expired {
                "expired"
            } else {
                "within original deadline"
            }
        )
        .expect("writing to String");
        for (effect, evidence) in &operation.effects {
            writeln!(
                output,
                "    {}: {}",
                escape(effect),
                escape(evidence.as_str())
            )
            .expect("writing to String");
        }
        if details {
            writeln!(
                output,
                "    Inspect: {}",
                escape(&super::status_command(snapshot, &operation.operation))
            )
            .expect("writing to String");
        }
    }
    if !snapshot.issues.is_empty() {
        output.push_str("\nPARTIAL INVENTORY:\n");
        for issue in &snapshot.issues {
            writeln!(output, "  {}", escape(issue)).expect("writing to String");
        }
    }

    output
}

fn write_wallet(output: &mut String, snapshot: &Fleet) {
    if let Some(wallet) = &snapshot.wallet {
        writeln!(
            output,
            "\nWallet: {} (uncertified mainnet balances)",
            escape(&wallet.principal)
        )
        .expect("writing to String");
        for (label, balance) in [("ICP", &wallet.icp), ("Cycles ledger", &wallet.cycles)] {
            writeln!(
                output,
                "  {label}: {}",
                escape(balance.display.as_deref().unwrap_or("UNKNOWN"))
            )
            .expect("writing to String");
            if let Some(error) = &balance.observation_error {
                writeln!(output, "    Observation: {}", escape(error)).expect("writing to String");
            }
        }
        writeln!(
            output,
            "  Receive ICP: {}\n  Ledger balances exclude cycles held by canisters.",
            escape(&wallet.icp_address)
        )
        .expect("writing to String");
    }
}

fn manager_notes(manager: &canic_host::FleetManager, details: bool) -> String {
    let mut output = String::new();
    if details && let Some(status) = &manager.reported {
        writeln!(
            output,
            "  Create/upload/install attempts: {}/{}/{}; child: {}",
            status.attempts[0],
            status.attempts[1],
            status.attempts[2],
            escape(status.worker.as_deref().unwrap_or("unresolved"))
        )
        .expect("writing to String");
    }
    for warning in super::manager_warnings(manager) {
        writeln!(output, "  {}", escape(&warning)).expect("writing to String");
    }
    if let Some(upgrade) = &manager.upgrade {
        writeln!(output, "  Upgrade: {}", super::upgrade_phase(upgrade))
            .expect("writing to String");
        if details && let Some(status) = &upgrade.reported {
            writeln!(
                output,
                "  Upload/install attempts: {}/{}; version: {} → {}",
                status.attempts[0],
                status.attempts[1],
                status
                    .previous_version
                    .map_or_else(|| "unknown".into(), |v| v.to_string()),
                status
                    .observed_version
                    .map_or_else(|| "unknown".into(), |v| v.to_string())
            )
            .expect("writing to String");
        }
        if details {
            writeln!(
                output,
                "  Upgrade operation: {}",
                escape(&upgrade.operation)
            )
            .expect("writing to String");
        }
    }
    output
}
