//! Lookup of the application-owned entity in its selected database.
/// Declare the bounded unique-account lookup in an application with an IC DB dependency.
#[macro_export]
macro_rules! declare_account_row_lookup {
    () => {
        /// Optional IC DB lookup for applications with a unique issuer/subject index.
        /// # Panics
        /// Refuses an incompatible index, oversized row or conflicting access.
        #[must_use]
        pub fn account_row<E: ::ic_db::Entity>(
            database: &impl ::ic_db::QuerySession<E>,
            account: $crate::sharding::provisioning::AuthSubject,
        ) -> Option<E> {
            assert!(
                E::SCHEMA.indexes.iter().any(|index| {
                    index.unique
                        && index.name == "issuer,subject"
                        && index.fields == ["issuer", "subject"]
                }),
                "provisioning requires a unique issuer,subject index"
            );
            let row = database
                .entity_query()
                .using_index(
                    "issuer,subject",
                    &[account.issuer.into(), account.subject.into()],
                )
                .work_limit(1)
                .first()
                .expect("lookup provisioned account")?;
            let encoded = row.encode().expect("encode provisioned account");
            assert!(encoded.len() <= 1024, "provisioning row exceeds 1 KiB");

            Some(row)
        }
    };
}
