use crate::{custody, store_maintenance as maintenance, stored, upgrade};

#[test]
fn complete_root_custody_fits_combined_budget() {
    let preservation = maintenance::Preservation {
        after_removed: false,
        catalog: ic_wasm_store_protocol::preservation::Catalog {
            quota: ic_wasm_store_protocol::Quota {
                reserved_bytes: u64::MAX,
                releases: u64::MAX,
            },
            reserved_bytes: u64::MAX,
            releases: u64::MAX,
            artifacts: u64::MAX,
            chunks: u64::MAX,
        },
        after: Some(ic_wasm_store_protocol::Release {
            name: "n".repeat(64),
            version: "v".repeat(64),
        }),
        observed: u64::MAX,
        digest: [255; 32],
        complete: true,
    };
    let operation = maintenance::Status {
        approval: maintenance::Approval {
            store: "s".repeat(63),
            previous_module: [254; 32],
            module_hash: [255; 32],
            attempt: ic_wasm_store_protocol::MaintenanceAttempt {
                sequence: u64::MAX,
                operation: [255; 32],
            },
            expires_at_ns: u64::MAX,
        },
        operator: "o".repeat(63),
        phase: maintenance::Phase::Ready,
        stop_request: Some([255; 32]),
        failure: Some(crate::Failure::Rejected(u32::MAX)),
        preservation: Some(preservation.clone()),
        installation: Some(maintenance::Installation {
            upload_request: [255; 32],
            request: Some([255; 32]),
            sender_version: Some(u64::MAX),
            start_request: Some([255; 32]),
            verification: Some(preservation),
            activation_request: Some([255; 32]),
        }),
    };
    let source = stored::Delivery {
        reference: stored::Reference {
            upgrade_hooks: false,
            store: "s".repeat(63),
            manifest: ic_wasm_store_protocol::Manifest {
                release: ic_wasm_store_protocol::Release {
                    name: "n".repeat(64),
                    version: "v".repeat(64),
                },
                hash: [255; 32],
                bytes: u64::MAX,
                chunks: vec![[255; 32]; ic_wasm_store_protocol::MAX_CHUNKS],
            },
        },
        operation: [255; 32],
        state: stored::PinState::Retained,
        cache_deadline: Some(u64::MAX),
    };
    let child = custody::Custody {
        creation: crate::Status {
            approval: Some(crate::Approval {
                manager: "r".repeat(63),
                module_hash: [255; 32],
                creation_cycles: u64::MAX,
                execute_at_ns: u64::MAX,
                expires_at_ns: u64::MAX,
            }),
            phase: crate::Phase::Ready,
            worker: Some("c".repeat(63)),
            attempts: [u8::MAX; 3],
            requests: [Some([255; 32]); 3],
            creation_refund: Some(u128::MAX),
            observed_module: Some(vec![255; 32]),
            failure: Some(crate::Failure::Rejected(u32::MAX)),
            ..Default::default()
        },
        upgrades: vec![
            upgrade::Status {
                approval: Some(upgrade::Approval {
                    manager: "r".repeat(63),
                    child: "c".repeat(63),
                    previous_module: [254; 32],
                    module_hash: [255; 32],
                    execute_at_ns: u64::MAX,
                    expires_at_ns: u64::MAX,
                }),
                phase: upgrade::Phase::Ready,
                attempts: [u8::MAX; 2],
                requests: [Some([255; 32]); 2],
                previous_version: Some(u64::MAX),
                observed_version: Some(u64::MAX),
                failure: Some(crate::Failure::Rejected(u32::MAX)),
            };
            8
        ],
    };
    let sources = stored::Sources {
        creation: source.clone(),
        upgrades: vec![source; 8],
    };
    let value = custody::Root {
        stored: stored::Custody {
            children: vec![child.clone(); 3],
            sources: vec![Some(sources); 3],
        },
        store_operation: Some(operation.clone()),
    };
    let bytes = canic::method::encode_frame(
        &value,
        canic::method::Frame {
            method: custody::ROOT,
            direction: ic_wire::Direction::Response,
        },
        custody::ROOT_LIMITS,
    )
    .unwrap();
    assert_eq!(
        canic::method::decode_frame::<custody::Root>(
            &bytes,
            canic::method::Frame {
                method: custody::ROOT,
                direction: ic_wire::Direction::Response
            },
            custody::ROOT_LIMITS
        )
        .unwrap(),
        value
    );
    let history = custody::RootHistory {
        current: value,
        store_history: vec![operation; 8 - 1],
    };
    let bytes_history = ic_wire::evolution::encode_closed_core(
        &history,
        ic_wire::Encoding::Payload,
        custody::ROOT_HISTORY_LIMITS,
    )
    .unwrap();
    assert_eq!(
        crate::tests::decode_payload::<custody::RootHistory>(
            &bytes_history,
            custody::ROOT_HISTORY_LIMITS
        )
        .unwrap(),
        history
    );
    // Same tuple shape as Root's CUJC payload, including both full child journals.
    // The existing checked journal lease must fit every admitted record at its worst field sizes.
    let child_journal = (
        &child.creation,
        child.upgrades.last().unwrap(),
        &child.upgrades[..8 - 1],
    );
    let journal = (
        vec![(0_u8, child_journal), (1_u8, child_journal)],
        &history.current.store_operation,
        &history.store_history,
    );
    let stable_limits = ic_wire::Limits {
        bytes: 16_384 - 4,
        allocation: 2 * (1 + 8) * crate::LIMITS.allocation + 8 * maintenance::LIMITS.allocation,
        nodes: 2 * (1 + 8) * crate::LIMITS.nodes + 8 * maintenance::LIMITS.nodes,
        depth: crate::LIMITS.depth + 5,
    };
    let journal_bytes =
        ic_wire::evolution::encode_closed_core(&journal, ic_wire::Encoding::Payload, stable_limits)
            .unwrap();
    assert!(journal_bytes.len() + 4 <= 16_384);
    type ChildJournal = (crate::Status, upgrade::Status, Vec<upgrade::Status>);
    let decoded: (
        Vec<(u8, ChildJournal)>,
        Option<maintenance::Status>,
        Vec<maintenance::Status>,
    ) = crate::tests::decode_payload(&journal_bytes, stable_limits).unwrap();
    assert_eq!(decoded.1, history.current.store_operation);
    assert_eq!(decoded.2, history.store_history);
    assert!(
        canic::method::decode_frame::<stored::Custody>(
            &bytes,
            canic::method::Frame {
                method: stored::CUSTODY,
                direction: ic_wire::Direction::Response
            },
            stored::LIMITS
        )
        .is_err()
    );
}
