//! A role reserving both allocations from its initial install. The controller
//! upgrades into maintenance, resumes it, then reopens the published target.
#[path = "../src/transition_model.rs"]
pub mod transition_model;
ic_db::include_schema!();
use ic_db::{CompiledCanister, CopyStatus, Database, Schema, SchemaCopy, SchemaTransition, Store};
use ic_platform_runtime as runtime;
use ic_storage::{DefaultMemoryImpl, MemoryRuntime, StableKey};
use transition_model::{After, Before, Indexed, IndexedRow, Original, OriginalRow};

mod before {
    canic::mount_db!(schema = super::Before);
    pub(super) fn seed() {
        let db = canic::db!();
        for id in 1..=3 {
            db.insert(&super::OriginalRow { id, score: 10 * id })
                .unwrap();
        }
    }
}
mod after {
    canic::mount_db!(schema = super::After);
    pub(super) fn id_by_score(score: u64) -> Option<u64> {
        use super::IndexedRow;
        canic::db!()
            .query::<IndexedRow>()
            .eq(IndexedRow::SCORE, score)
            .work_limit(1)
            .try_one()
            .unwrap()
            .map(|row| row.id)
    }
}

fn host(fresh: bool) -> MemoryRuntime<DefaultMemoryImpl> {
    canic::storage::bootstrap(
        Default::default(),
        fresh,
        "app",
        &[Original::KEY, Indexed::KEY],
        65536,
    )
}

fn schemas() -> (Schema, Schema) {
    ((Before::STORES[0].schema)(), (After::STORES[0].schema)())
}

fn transition(version: u32) -> SchemaTransition {
    let (source, target) = schemas();
    SchemaTransition::new(&source, &target, "add-score-index", version, &[]).unwrap()
}

fn resume(h: &MemoryRuntime<DefaultMemoryImpl>, version: u32) -> SchemaCopy {
    let (source, target) = schemas();
    SchemaCopy::resume(
        h.open_memory(&StableKey::parse(Original::KEY).unwrap())
            .unwrap(),
        h.open_memory(&StableKey::parse(Indexed::KEY).unwrap())
            .unwrap(),
        source,
        target,
        &transition(version),
    )
    .expect("exact copy identity")
}
fn guard() -> Result<(), std::convert::Infallible> {
    Ok(())
}
fn fail(error: impl std::fmt::Debug) -> ! {
    panic!("invalid lifecycle argument: {error:?}")
}
fn mode(bytes: &[u8]) -> Result<u8, &'static str> {
    match bytes {
        [value @ 0..=3] => Ok(*value),
        _ => Err("expected one lifecycle mode"),
    }
}

#[runtime::init(runtime = runtime, guard = guard, decode = canic::lifecycle::empty_arguments, max_bytes = 0, on_error = fail)]
fn install((): ()) {
    canic::lifecycle::initialize_diagnostics();
    before::database::attach(
        &host(true),
        Some(([1; 16], runtime::system::canister_self())),
    );
}

#[runtime::post_upgrade(runtime = runtime, guard = guard, decode = mode, max_bytes = 1, on_error = fail)]
fn reopen(mode: u8) {
    canic::lifecycle::initialize_diagnostics();
    let h = host(false);
    match mode {
        0 => before::database::attach(&h, None),
        1 => {
            let (source, target) = schemas();
            Database::open(
                h.open_memory(&StableKey::parse(Original::KEY).unwrap())
                    .unwrap(),
                source.clone(),
            )
            .unwrap()
            .begin_maintenance(&transition(1))
            .unwrap()
            .begin_copy(
                h.open_memory(&StableKey::parse(Indexed::KEY).unwrap())
                    .unwrap(),
                source,
                target,
                [2; 16],
            )
            .unwrap();
        }
        2 => {
            resume(&h, 1);
        }
        3 => after::database::attach(&h, None),
        _ => unreachable!(),
    }
}

#[canic::update(guard = canic::guard::require_controller)]
fn seed() {
    before::seed();
}

#[canic::query]
fn id_by_score(score: u64) -> Option<u64> {
    after::id_by_score(score)
}

#[canic::update(guard = canic::guard::require_controller)]
fn advance(version: u32) -> bool {
    let mut copy = resume(&host(false), version);
    match copy.status() {
        CopyStatus::Copying(_) => {
            copy.copy_next::<OriginalRow, IndexedRow>(1, 4096, |row, _| {
                Ok(IndexedRow {
                    id: row.id,
                    score: row.score,
                })
            })
            .unwrap();
        }
        CopyStatus::Validating => {
            copy.validate_next(1).unwrap();
        }
        CopyStatus::ReadyToPublish => return true,
        _ => panic!("unexpected copy phase"),
    }
    matches!(copy.status(), CopyStatus::ReadyToPublish)
}

#[canic::update(guard = canic::guard::require_controller)]
fn publish() {
    resume(&host(false), 1)
        .publish()
        .expect("fully validated target");
}
