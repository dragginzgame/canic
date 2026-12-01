//! Current DB role and its optional remote browse witness.
include!("shared.rs");

#[cfg(feature = "browse")]
mod browse {
    use crate::{
        database,
        model::{Project, Route},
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
            entities: &[BrowseEntity {
                entity: Project::SCHEMA.name,
                fields: &["id"],
            }],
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
