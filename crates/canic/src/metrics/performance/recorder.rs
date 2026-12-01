//! Only compile-time export names can allocate a recorder entry.

use super::{Measurement, Page};
use crate::metrics::store;
use ic_metrics::MeasurementSummary;
use std::{
    cell::RefCell,
    collections::BTreeMap,
    ops::Bound::{Excluded, Unbounded},
};

crate::__canic_report_mount!("canic:module:endpoint-metrics");

///
/// UpdateInstructions
/// Stores the instruction samples for completed application updates.
///

struct UpdateInstructions;

impl store::Source for UpdateInstructions {
    type Storage = RefCell<BTreeMap<&'static str, MeasurementSummary>>;
}

/// Read the instruction counter selected by the update entrypoint.
#[must_use]
pub fn start(counter: u32) -> u64 {
    ic0::performance_counter(counter)
}

/// Record one completed update against the same counter used at entry.
pub fn finish(name: &'static str, counter: u32, start: u64) {
    let elapsed = ic0::performance_counter(counter) - start;
    store::open::<UpdateInstructions>()
        .borrow_mut()
        .entry(name)
        .or_default()
        .record(elapsed);
}

pub(crate) fn page(after: Option<&str>) -> Page {
    let Some(storage) = store::get::<UpdateInstructions>() else {
        return Page {
            measurements: Vec::new(),
            next: None,
        };
    };
    let entries = storage.borrow();
    let mut rows = entries.range::<str, _>((after.map_or(Unbounded, Excluded), Unbounded));
    let measurements: Vec<_> = rows
        .by_ref()
        .take(16)
        .map(|(&name, summary)| {
            let aggregate = summary.aggregate();
            let overflowed = aggregate.samples_overflowed() || aggregate.total_overflowed();

            Measurement {
                endpoint: name.to_owned(),
                calls: aggregate.samples(),
                latest: summary.latest().expect("recorded sample"),
                average: (!overflowed).then(|| {
                    u64::try_from(aggregate.total() / u128::from(aggregate.samples()))
                        .expect("average of u64 samples")
                }),
                maximum: aggregate.maximum().expect("recorded sample"),
                overflowed,
            }
        })
        .collect();
    let next = rows
        .next()
        .and_then(|_| measurements.last().map(|row| row.endpoint.clone()));

    Page { measurements, next }
}
