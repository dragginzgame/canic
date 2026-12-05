//! Layout of the declared application tree, independent of controller observations.

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};

pub(crate) const COORDINATOR_BADGE: &str = "[COORDINATOR]";
pub(crate) const ROOT_BADGE: &str = "[ROOT]";
pub(crate) const STORE_BADGE: &str = "[WASM_STORE]";

pub(crate) fn infrastructure_badge(canister_type: &str) -> Option<&'static str> {
    match canister_type {
        "root" => Some(ROOT_BADGE),
        "wasm-store" => Some(STORE_BADGE),
        "coordinator" => Some(COORDINATOR_BADGE),
        _ => None,
    }
}

pub(crate) fn badge_color(badge: &str) -> Option<&'static str> {
    match badge {
        COORDINATOR_BADGE => Some("38;5;110"),
        ROOT_BADGE => Some("38;5;109"),
        STORE_BADGE => Some("38;5;145"),
        _ => None,
    }
}

/// Apply trusted ANSI styles after Host has escaped and aligned each data row.
pub(crate) fn color_rows(
    table: String,
    headers: usize,
    styles: impl Iterator<Item = Option<&'static str>>,
    color: bool,
) -> String {
    if !color {
        return table;
    }
    let mut styles = std::iter::repeat_n(None, headers).chain(styles);
    table
        .split('\n')
        .map(|line| match styles.next().flatten() {
            Some(style) => format!("\x1b[{style}m{line}\x1b[0m"),
            None => line.to_owned(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn type_label(canister_type: &str) -> &str {
    infrastructure_badge(canister_type).unwrap_or(canister_type)
}

/// Order report records by declared parent, retaining context for filtered reports.
pub(crate) fn labeled<'a, T>(
    records: &'a [T],
    slot: impl Fn(&'a T) -> (&'a str, Option<&'a str>),
    badge: impl Fn(&T) -> Option<&'static str>,
) -> Vec<(String, &'a T)> {
    let by_name: BTreeMap<_, _> = records.iter().map(|item| (slot(item).0, item)).collect();
    rows(records.iter().map(&slot))
        .into_iter()
        .map(|(name, prefix)| {
            let item = by_name[name];
            let mut label = format!("{prefix}{}", badge(item).unwrap_or(name));
            if let Some(parent) = slot(item).1
                && !by_name.contains_key(parent)
            {
                label.push_str(&format!(" (parent: {parent})"));
            }
            (label, item)
        })
        .collect()
}

/// Slots and branch prefixes in stable parent-before-child order.
pub(crate) fn rows<'a>(
    parents: impl IntoIterator<Item = (&'a str, Option<&'a str>)>,
) -> Vec<(&'a str, String)> {
    let parents: BTreeMap<_, _> = parents.into_iter().collect();
    let mut children = BTreeMap::<_, Vec<_>>::new();
    for (&slot, &parent) in &parents {
        if let Some(parent) = parent {
            children.entry(parent).or_default().push(slot);
        }
    }
    for siblings in children.values_mut() {
        siblings.sort_by_key(|slot| *slot != canic_host::WASM_STORE_SLOT);
    }
    let mut rows = Vec::new();
    let mut visited = BTreeSet::new();
    for (slot, parent) in &parents {
        if parent.is_none_or(|parent| !parents.contains_key(parent)) {
            walk(&children, slot, "", "", &mut visited, &mut rows);
        }
    }
    // Loaded configuration is validated. Keep malformed synthetic/partial snapshots
    // finite and visible rather than dropping an entire cycle from a report.
    for slot in parents.keys() {
        if !visited.contains(slot) {
            walk(&children, slot, "", "", &mut visited, &mut rows);
        }
    }
    rows
}

fn walk<'a>(
    by_parent: &BTreeMap<&'a str, Vec<&'a str>>,
    slot: &'a str,
    prefix: &str,
    carry: &str,
    visited: &mut BTreeSet<&'a str>,
    rows: &mut Vec<(&'a str, String)>,
) {
    if !visited.insert(slot) {
        return;
    }
    rows.push((slot, prefix.into()));
    let Some(children) = by_parent.get(slot) else {
        return;
    };
    for (index, child) in children.iter().enumerate() {
        let last = index + 1 == children.len();
        walk(
            by_parent,
            child,
            &format!("{carry}{}", if last { "└─ " } else { "├─ " }),
            &format!("{carry}{}", if last { "   " } else { "│  " }),
            visited,
            rows,
        );
    }
}
