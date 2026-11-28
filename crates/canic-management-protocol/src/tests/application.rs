use crate::{application::*, children::ChildId, custody, stored, upgrade};

#[test]
fn maximum_application_history_fits_and_incomplete_effect_custody_refuses() {
    let arguments = Arguments::new(vec![255; MAX_ARGUMENT_BYTES]).unwrap();
    let mut maintenance = Maintenance {
        operator: "x".repeat(63),
        arguments: arguments.clone(),
        attempt: 1,
        phase: MaintenancePhase::Active,
        requests: [Some([1; 32]); 4],
        before: Some(arguments.clone()),
        after: Some(arguments.clone()),
    };
    assert!(maintenance.valid());
    let lifecycle = Lifecycle {
        upgrade_hooks: true,
        creation: arguments,
        upgrades: vec![maintenance.clone(); 8],
    };
    let value = Custody {
        children: [ChildId::FIRST, ChildId::SECOND]
            .into_iter()
            .map(|slot| ChildCustody {
                slot,
                journal: custody::Custody {
                    creation: Default::default(),
                    upgrades: vec![],
                },
                sources: None,
                lifecycle: Some(lifecycle.clone()),
            })
            .collect(),
        store_operation: None,
        store_history: vec![],
    };
    let encoding = canic::method::Frame {
        method: CUSTODY,
        direction: ic_wire::Direction::Response,
    };
    let bytes = canic::method::encode_frame(&value, encoding, LIMITS).unwrap();
    assert_eq!(
        canic::method::decode_frame::<Custody>(&bytes, encoding, LIMITS).unwrap(),
        value
    );
    maintenance.requests[3] = None;
    assert!(!maintenance.valid());
    maintenance.requests[3] = Some([1; 32]);
    maintenance.after = None;
    assert!(!maintenance.valid());
    maintenance.phase = MaintenancePhase::Inspected;
    maintenance.requests[3] = None;
    maintenance.after = maintenance.before.clone();
    assert!(maintenance.valid());
}

#[test]
fn upgrade_pin_binds_arguments_attempt_and_permanent_slot() {
    let mut value = Upgrade {
        source: Stage {
            source: stored::Stage {
                approval: upgrade::Approval {
                    manager: "manager".into(),
                    child: "child".into(),
                    previous_module: [1; 32],
                    module_hash: [2; 32],
                    execute_at_ns: 10,
                    expires_at_ns: 20,
                },
                reference: stored::Reference {
                    upgrade_hooks: true,
                    store: "store".into(),
                    manifest: ic_wasm_store_protocol::Manifest {
                        release: ic_wasm_store_protocol::Release {
                            name: "catalog".into(),
                            version: "v2".into(),
                        },
                        hash: [2; 32],
                        bytes: 1,
                        chunks: vec![[2; 32]],
                    },
                },
            },
            arguments: Arguments::new(vec![7]).unwrap(),
        },
        attempt: 1,
    };
    let original = value.pin(ChildId::FIRST);
    value.source.source.reference.upgrade_hooks = false;
    assert_ne!(original, value.pin(ChildId::FIRST));
    value.source.source.reference.upgrade_hooks = true;
    let old_frame = canic::method::Frame {
        method: ic_wire::method_id("canic.root.stage_child_upgrade.v1"),
        direction: ic_wire::Direction::Request,
    };
    let input = crate::children::Request {
        slot: ChildId::FIRST,
        value: Replacement::Application(value.clone()),
    };
    let bytes = canic::method::encode_frame(&input, old_frame, LIMITS).unwrap();
    assert!(
        canic::method::decode_frame::<crate::children::Request<Replacement>>(
            &bytes,
            canic::method::Frame {
                method: STAGE_CHILD_UPGRADE,
                direction: ic_wire::Direction::Request
            },
            LIMITS
        )
        .is_err()
    );
    assert_ne!(original, value.pin(ChildId::SECOND));
    value.attempt = 2;
    assert_ne!(original, value.pin(ChildId::FIRST));
    value.attempt = 1;
    value.source.arguments = Arguments::new(vec![8]).unwrap();
    assert_ne!(original, value.pin(ChildId::FIRST));
}
