//! Current DB role and its optional remote browse witness.
#[cfg(all(feature = "funding-project", not(feature = "blob-receiver")))]
#[path = "../../canic-directory-witness/src/funding.rs"]
mod funding;

pub mod model;
ic_db::include_schema!();

use canic::db;
use model::{Hub, Project, Route};

canic::mount_db!(schema = Hub);

#[cfg(feature = "receiver")]
mod receiver;

#[cfg(not(feature = "receiver"))]
canic::mount_lifecycle!(install = install, reopen = reopen);

#[cfg(not(feature = "receiver"))]
fn install() {
    // Fixed nonce for this disposable fixture.
    open(Some((
        [3; 16],
        ic_platform_runtime::system::canister_self(),
    )));
}

#[cfg(not(feature = "receiver"))]
fn reopen() {
    open(None);
}

#[cfg(not(feature = "receiver"))]
fn open(install: Option<([u8; 16], ic_db::Principal)>) {
    let host = canic::storage::bootstrap(
        Default::default(),
        install.is_some(),
        "witness",
        &database::keys(),
        65536,
    );
    database::attach(&host, install);
}

// seed
// Insert the same primary key with distinct values in the two declared stores.
// limits : default
#[canic::update]
fn seed() {
    db!().insert(&Route { id: 1, value: 7 }).unwrap();
    let db = db!();
    #[cfg(feature = "browse")]
    db.insert(&model::Event {
        kind: model::EventKind::Opened,
        time: ic_db::Timestamp::from_millis(-42),
    })
    .unwrap();
    let mut batch = db.batch();
    let first = batch
        .insert_input(Project::insert().id(1).value(19))
        .unwrap();
    let second = batch
        .insert_input(Project::insert().id(2).value(20))
        .unwrap();
    batch.commit().unwrap();
    assert_eq!(first.created_at, second.created_at);
    assert_eq!(db.get::<Project>(2_u64).unwrap(), Some(second));
}

// replace_project
// Replace one timestamped row and compare the returned row with the stored value.
// limits : default
#[canic::update]
fn replace_project() -> u64 {
    let db = db!();
    let route = db
        .query::<Route>()
        .using_index("value", &[7_u64.into()])
        .first()
        .unwrap()
        .unwrap();
    assert_eq!(route.id, 1);
    let mut project = db.get::<Project>(1_u64).unwrap().unwrap();
    project.value += 1;
    let stored = db.replace(&project).unwrap();
    assert_eq!(stored.created_at, project.created_at);
    assert!(stored.updated_at > project.updated_at);
    assert_eq!(db.get::<Project>(1_u64).unwrap(), Some(stored.clone()));
    stored.value
}

// values
// Read one row from each store by entity type.
// limits : default
#[canic::query]
fn values() -> (u64, u64) {
    (
        db!().get::<Route>(1_u64).unwrap().unwrap().value,
        db!().get::<Project>(1_u64).unwrap().unwrap().value,
    )
}

// echo_id
// Round-trip the supplier's identifier across the mounted actor's Wire boundary.
// limits : default
#[canic::query]
fn echo_id(id: [u8; 16]) -> [u8; 16] {
    ic_db::Ulid::from_bytes(id).to_bytes()
}

const CURSOR_LIMITS: ic_wire::Limits = ic_wire::Limits {
    bytes: canic::method::LIMITS.bytes * 2,
    ..canic::method::LIMITS
};

// echo_cursor
// Expose the DB-owned cursor with a consumer-defined Wire budget.
// limits : CURSOR_LIMITS
#[canic::query(limits = CURSOR_LIMITS, reply_limits = CURSOR_LIMITS)]
fn echo_cursor(cursor: db::CursorBytes) -> db::CursorBytes {
    encode_cursor(&decode_cursor(&cursor).expect("invalid cursor"))
}

// project_page
// Read the next project from the disposable catalog in primary key order.
// limits : CURSOR_LIMITS
#[canic::query(limits = CURSOR_LIMITS, reply_limits = CURSOR_LIMITS)]
fn project_page(after: Option<db::CursorBytes>) -> (Vec<u64>, Option<db::CursorBytes>) {
    let after = after
        .as_ref()
        .map(decode_cursor)
        .transpose()
        .expect("invalid cursor");
    let page = db!()
        .query::<Project>()
        .after(after.as_ref())
        .limit(1)
        .fetch()
        .unwrap();
    (
        page.rows.iter().map(|row| row.id).collect(),
        page.next.as_ref().map(encode_cursor),
    )
}

const _: () = assert!(ic_db::QueryCursor::MAX_ENCODED_BYTES == canic::db::MAX_CURSOR_BYTES);
fn decode_cursor(bytes: &canic::db::CursorBytes) -> Result<ic_db::QueryCursor, ic_db::Error> {
    ic_db::QueryCursor::from_bytes(bytes.as_slice())
}
fn encode_cursor(cursor: &ic_db::QueryCursor) -> canic::db::CursorBytes {
    canic::db::CursorBytes::new(cursor.to_bytes()).expect("bounded DB cursor")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mounted_schema_returns_duplicate_write_error() {
        let host =
            canic::storage::bootstrap(Default::default(), true, "witness", &database::keys(), 64);
        database::attach(&host, Some(([3; 16], ic_db::Principal::from_slice(&[1]))));
        let db = db!();
        db.insert(&Route { id: 1, value: 7 }).unwrap();
        assert!(matches!(
            db.insert(&Route { id: 1, value: 8 }),
            Err(ic_db::Error::Exists)
        ));
        assert_eq!(db.get::<Route>(1_u64).unwrap().unwrap().value, 7);
    }
}

#[cfg(feature = "browse")]
mod browse {
    use crate::{
        database,
        model::{Event, Project, Route},
    };
    use ic_db::{BrowseEntity, BrowseStore, Entity};
    fn authorize(caller: ic_db::Principal) -> Result<(), String> {
        if caller.as_slice() == TEST_PRINCIPAL {
            Ok(())
        } else {
            Err("browse permission required".into())
        }
    }
    // Principal of the disposable browser fixture's deterministic Ed25519 signer.
    const TEST_PRINCIPAL: &[u8] = &[
        92, 108, 126, 169, 104, 55, 7, 41, 245, 23, 109, 118, 244, 101, 149, 101, 249, 57, 198,
        155, 128, 181, 166, 186, 3, 85, 108, 26, 2,
    ];
    const EXPOSED: &[BrowseStore<'_>] = &[
        BrowseStore {
            key: "witness.catalog.v1",
            entities: &[
                BrowseEntity {
                    entity: Project::SCHEMA.name,
                    fields: &["id"],
                },
                BrowseEntity {
                    entity: Event::SCHEMA.name,
                    fields: &["kind", "time"],
                },
            ],
        },
        BrowseStore {
            key: "witness.routes.v1",
            entities: &[BrowseEntity {
                entity: Route::SCHEMA.name,
                fields: &["id", "value"],
            }],
        },
    ];
    canic::mount_db_browse!(
        session = database::store::session,
        authorize = authorize,
        policy = EXPOSED,
        limits = canic::db::browse::PageLimits {
            rows: 8,
            bytes: 1024
        },
    );
}
