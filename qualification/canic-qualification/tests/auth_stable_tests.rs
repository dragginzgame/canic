//! Public stable receiver lifecycle through two upgrades of a live receiver.
use super::*;
use auth_single_root_tests::{admit, read};
use canic::auth::install::{Install, LimitsPolicy};

#[tokio::test]
async fn stable_session_and_logout_survive_fresh_root_pulls() {
    use auth_issuer_tests as issuer_test;
    use canic::auth::issuer;
    let mut f = fixture(false).await;
    let pic = f.owner.client();
    let target = pic
        .create_canister_with_settings(Some(f.installer), None)
        .await;
    f.target = target;
    pic.add_cycles(target, 3_000_000_000_000).await;
    let wasm = std::fs::read(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/auth/stable.wasm"),
    )
    .unwrap();
    let now = pic.get_time().await.as_nanos_since_unix_epoch();
    let mut grant = grant(target, now);
    grant.grant.scopes = auth_wire::List::new(
        ["read", "write"]
            .map(|s| auth_wire::Text::new(s.into()).unwrap())
            .to_vec(),
    )
    .unwrap();
    let args = Install {
        root: Principal::from_slice(f.root.as_slice()),
        issuer: grant.issuer,
        audience: grant.audience.application_id,
        network: grant.audience.canonical_network_id,
        role: "user".into(),
        pool_enrollment: false,
        limits: LimitsPolicy {
            default_session_secs: 60,
            max_session_secs: 300,
            max_proof_ttl_ns: 60 * SECOND,
            max_sessions: None,
            max_admitted_logins: None,
        },
        application: vec![],
    }
    .encode()
    .unwrap();
    pic.install_canister(target, wasm.clone(), args.clone(), Some(f.installer))
        .await;
    let restored = async || {
        let method = ic_wire::method_id("restored");
        let frame = |direction| canic::method::Frame { method, direction };
        let request = canic::method::encode_frame(
            &(),
            frame(ic_wire::Direction::Request),
            canic::method::LIMITS,
        )
        .unwrap();
        assert!(
            pic.query_call(target, f.installer, "restored", request.clone())
                .await
                .is_err()
        );
        let bytes = pic
            .query_call(
                target,
                CanisterId::from_slice(grant.issuer.as_slice()),
                "restored",
                request,
            )
            .await
            .unwrap();
        canic::method::decode_frame::<Option<bool>>(
            &bytes,
            frame(ic_wire::Direction::Response),
            canic::method::LIMITS,
        )
        .unwrap()
    };
    assert_eq!(restored().await, Some(false));
    let reply = pic
        .update_call(
            f.root,
            f.installer,
            "change_auth_access",
            enrollment_request(
                enrollment::CHANGE_ACCESS,
                &enrollment::AccessChange::Grant(grant.clone()),
            ),
        )
        .await
        .unwrap();
    enrollment_response::<Result<(), enrollment::Error>>(enrollment::CHANGE_ACCESS, &reply)
        .unwrap();
    receiver_refresh(pic, target, f.installer).await.unwrap();
    pic.advance_time(Duration::from_secs(3)).await;
    pic.tick().await;
    let (browser, input) = input(now);
    let frame = EstablishSession::encode_request(&input).unwrap();
    let session = admit(pic, target, browser, &frame).await.unwrap();
    assert_eq!(
        session.ext.as_ref().unwrap().as_slice(),
        b"qualification-binding"
    );
    let application_id = async |caller| {
        let method = ic_wire::method_id("application_user_id");
        let frame = |direction| canic::method::Frame { method, direction };
        let bytes = canic::method::encode_frame(
            &(),
            frame(ic_wire::Direction::Request),
            canic::method::LIMITS,
        )
        .unwrap();
        let reply = pic
            .query_call(target, caller, "application_user_id", bytes)
            .await
            .unwrap();
        canic::method::decode_frame::<Option<Vec<u8>>>(
            &reply,
            frame(ic_wire::Direction::Response),
            canic::method::LIMITS,
        )
        .unwrap()
    };
    assert_eq!(
        application_id(browser).await.as_deref(),
        Some(b"qualification-binding".as_slice())
    );
    let (new_user, new_proof) = credential::signed_with_binding(
        now,
        11,
        2,
        grant.issuer,
        Principal::from_slice(&[3]),
        &["read", "write"],
        None,
    );
    pic.advance_time(Duration::from_secs(3)).await;
    pic.tick().await;
    admit(
        pic,
        target,
        new_user,
        &EstablishSession::encode_request(&new_proof).unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(application_id(new_user).await, None);
    exercise_coordinator(
        pic,
        target,
        browser,
        new_user,
        grant.issuer,
        session.subject,
        now,
    )
    .await;
    let issue = issuer_test::request(1);
    let issued = issuer_test::call(&f, issuer_test::account(), issuer::ISSUE, &issue)
        .await
        .unwrap();
    let mut other_login = issuer_test::request(2);
    other_login.login_id = [2; 32];
    other_login.browser_public_key = SigningKey::from_bytes(&[12; 32]).verifying_key().to_bytes();
    let original = issuer_test::call(&f, issuer_test::account(), issuer::ISSUE, &other_login)
        .await
        .unwrap();
    let renewal = issuer_test::renew(&issue, 1);
    let method_frame = |method: &str, direction| canic::method::Frame {
        method: ic_wire::method_id(method),
        direction,
    };
    let fault = "reject_issuer_reply";
    pic.update_call(
        target,
        f.installer,
        fault,
        canic::method::encode_frame(
            &true,
            method_frame(fault, ic_wire::Direction::Request),
            canic::method::LIMITS,
        )
        .unwrap(),
    )
    .await
    .unwrap();
    assert!(
        pic.update_call(
            target,
            issuer_test::browser(&issue),
            "canic_renew_portable_credential",
            issuer_test::frame(issuer::RENEW, &renewal)
        )
        .await
        .is_err()
    );
    let upgrade = async |args| {
        canic_qualification::upgrade_stopped(pic, target, wasm.clone(), args, Some(f.installer))
            .await
    };
    for (artifact, reason) in [
        ("damaged", "open Auth receiver checkpoint"),
        (
            "changed-login-limit",
            "open Auth receiver checkpoint: Configuration",
        ),
    ] {
        let successor = std::fs::read(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join(format!("../../target/auth/{artifact}.wasm")),
        )
        .unwrap();
        let refused =
            canic_qualification::upgrade_stopped(pic, target, successor, vec![], Some(f.installer))
                .await
                .unwrap_err();
        assert!(refused.reject_message.contains(reason), "{refused:?}");
        assert_eq!(read(pic, target, browser).await.unwrap(), session);
    }
    upgrade(vec![]).await.unwrap();
    assert_eq!(restored().await, Some(true));
    assert_eq!(
        issuer_test::call(
            &f,
            issuer_test::account(),
            issuer::RECONCILE,
            &issuer_test::lookup(&issue)
        )
        .await,
        Ok(issued)
    );
    assert_eq!(
        issuer_test::call(
            &f,
            issuer_test::browser(&issue),
            issuer::RECONCILE,
            &issuer::Lookup::Renew(renewal.clone())
        )
        .await,
        Ok(issuer::Status::Unresolved)
    );
    let stale = "stale_callback";
    let reply = pic
        .update_call(
            target,
            issuer_test::browser(&issue),
            stale,
            canic::method::encode_frame(
                &renewal,
                method_frame(stale, ic_wire::Direction::Request),
                canic_auth_witness::CALLBACK_LIMITS,
            )
            .unwrap(),
        )
        .await
        .unwrap();
    assert!(
        canic::method::decode_frame::<bool>(
            &reply,
            method_frame(stale, ic_wire::Direction::Response),
            canic::method::LIMITS
        )
        .unwrap()
    );
    let next = issuer_test::renew(&other_login, 1);
    let renewed = issuer_test::call(&f, issuer_test::browser(&other_login), issuer::RENEW, &next)
        .await
        .unwrap();
    assert_eq!(
        issuer_test::claims(&renewed).login_deadline_ns,
        issuer_test::claims(&original).login_deadline_ns
    );
    assert_eq!(
        issuer_test::claims(&renewed).browser_public_key,
        other_login.browser_public_key
    );
    assert_ne!(original, renewed);
    assert_eq!(
        issuer_test::call(&f, issuer_test::browser(&other_login), issuer::RENEW, &next).await,
        Ok(renewed.clone())
    );

    // A receiver added after the issuer upgrade admits the same browser independently.
    let later = pic
        .create_canister_with_settings(Some(f.installer), None)
        .await;
    pic.add_cycles(later, 3_000_000_000_000).await;
    let mut install = Install::decode(&args).unwrap();
    install.issuer = issuer_test::principal(target);
    pic.install_canister(
        later,
        wasm.clone(),
        install.encode().unwrap(),
        Some(f.installer),
    )
    .await;
    let mut later_grant = grant.clone();
    later_grant.receiver = issuer_test::principal(later);
    later_grant.issuer = install.issuer;
    let reply = pic
        .update_call(
            f.root,
            f.installer,
            "change_auth_access",
            enrollment_request(
                enrollment::CHANGE_ACCESS,
                &enrollment::AccessChange::Grant(later_grant.clone()),
            ),
        )
        .await
        .unwrap();
    enrollment_response::<Result<(), enrollment::Error>>(enrollment::CHANGE_ACCESS, &reply)
        .unwrap();
    receiver_refresh(pic, later, f.installer).await.unwrap();
    let issuer::Status::Issued { credential, .. } = renewed else {
        panic!("expected renewed proof")
    };
    let mut proof = SessionInput {
        credential,
        scopes: auth_wire::List::new(vec![auth_wire::Text::new("write".into()).unwrap()]).unwrap(),
        ttl_secs: Some(30),
    };
    let device = issuer_test::browser(&other_login);
    pic.advance_time(Duration::from_secs(3)).await;
    assert_eq!(
        admit(
            pic,
            later,
            device,
            &EstablishSession::encode_request(&proof).unwrap()
        )
        .await,
        Err(AdmissionRefusal::ScopeRejected)
    );
    pic.advance_time(Duration::from_secs(3)).await;
    proof.scopes =
        auth_wire::List::new(other_login.grants.as_slice()[0].scopes.as_slice().to_vec()).unwrap();
    let later_session = admit(
        pic,
        later,
        device,
        &EstablishSession::encode_request(&proof).unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(later_session.issuer, install.issuer);
    assert_eq!(
        later_session.subject,
        issuer_test::principal(issuer_test::account())
    );
    assert_eq!(issuer_test::observe(&f).await.signatures, 3);
    assert!(read(pic, target, browser).await.is_err());
    receiver_refresh(pic, target, f.installer).await.unwrap();
    assert_eq!(read(pic, target, browser).await.unwrap(), session);
    assert_eq!(
        application_id(browser).await.as_deref(),
        Some(b"qualification-binding".as_slice())
    );
    assert_eq!(application_id(new_user).await, None);
    let reply = pic
        .update_call(
            target,
            browser,
            "canic_logout_portable_session",
            Logout::encode_request(&()).unwrap(),
        )
        .await
        .unwrap();
    assert!(matches!(
        Logout::decode_response(&reply).unwrap(),
        LogoutResult::Revoked(_)
    ));
    upgrade(vec![]).await.unwrap();
    receiver_refresh(pic, target, f.installer).await.unwrap();
    assert!(read(pic, target, browser).await.is_err());
    assert!(matches!(
        admit(pic, target, browser, &frame).await,
        Err(AdmissionRefusal::Revoked | AdmissionRefusal::ReplayConflict)
    ));
    let revoked = pic
        .update_call(
            f.root,
            f.installer,
            "change_auth_access",
            enrollment_request(
                enrollment::CHANGE_ACCESS,
                &enrollment::AccessChange::Revoke(grant.clone()),
            ),
        )
        .await
        .unwrap();
    enrollment_response::<Result<(), enrollment::Error>>(enrollment::CHANGE_ACCESS, &revoked)
        .unwrap();
    receiver_refresh(pic, target, f.installer).await.unwrap();
    assert_eq!(
        coordinator_write(pic, target, browser).await,
        Err(SessionReadRefusal::Revoked)
    );
    pic.advance_time(Duration::from_secs(601)).await;
    pic.tick().await;
    assert_eq!(
        coordinator_write(pic, target, browser).await,
        Err(SessionReadRefusal::Unavailable)
    );
    pic.reinstall_canister(target, wasm, args, Some(f.installer))
        .await
        .unwrap();
    assert_eq!(restored().await, Some(false));
    f.close().await;
}

async fn exercise_coordinator(
    pic: &PocketIc,
    target: CanisterId,
    browser: CanisterId,
    other: CanisterId,
    issuer: Principal,
    subject: Principal,
    now: u64,
) {
    let write = async |caller| coordinator_write(pic, target, caller).await;
    assert_eq!(write(browser).await, Err(SessionReadRefusal::ScopeRejected));
    let (writer, proof) = credential::signed(now, 10, 1, issuer, subject, &["read", "write"]);
    assert_eq!(
        write(writer).await,
        Err(SessionReadRefusal::MissingOrExpired)
    );
    // Refill the receiver’s proof verification budget after the first browser login.
    pic.advance_time(Duration::from_secs(3)).await;
    pic.tick().await;
    admit(
        pic,
        target,
        writer,
        &EstablishSession::encode_request(&proof).unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(write(writer).await, Ok((issuer, subject)));
    exercise_project_guard(pic, target, writer, other, browser).await;
    let (gate, mut held) = auth_enrollment_tests::held_gate(pic).await;
    let message = pic
        .submit_call(
            target,
            writer,
            "coordinate_write",
            write_request(Some(gate)),
        )
        .await
        .unwrap();
    let deferred = pic
        .submit_call(
            target,
            writer,
            "project_write",
            project_write_request(Some(gate)),
        )
        .await
        .unwrap();
    let tokens = auth_enrollment_tests::pending(&held, pic, 2).await;
    let logout = pic
        .update_call(
            target,
            writer,
            "canic_logout_portable_session",
            Logout::encode_request(&()).unwrap(),
        )
        .await
        .unwrap();
    assert!(matches!(
        Logout::decode_response(&logout).unwrap(),
        LogoutResult::Revoked(_)
    ));
    for token in tokens {
        held.release(pic, &token).await.unwrap();
    }
    let reply = pic.await_call(deferred).await.unwrap();
    assert_eq!(
        enrollment_response::<Result<u32, canic_auth_witness::ProjectError>>(
            ic_wire::method_id("project_write"),
            &reply
        ),
        Err(canic_auth_witness::ProjectError::Forbidden)
    );
    assert!(matches!(
        write_result(&pic.await_call(message).await.unwrap()),
        Err(SessionReadRefusal::MissingOrExpired | SessionReadRefusal::Revoked)
    ));
}

fn write_frame(direction: ic_wire::Direction) -> canic::method::Frame {
    canic::method::Frame {
        method: ic_wire::method_id("coordinate_write"),
        direction,
    }
}

fn write_request(gate: Option<CanisterId>) -> Vec<u8> {
    canic::method::encode_frame(
        &gate,
        write_frame(ic_wire::Direction::Request),
        canic::method::LIMITS,
    )
    .unwrap()
}

fn write_result(bytes: &[u8]) -> Result<(Principal, Principal), SessionReadRefusal> {
    canic::method::decode_frame(
        bytes,
        write_frame(ic_wire::Direction::Response),
        canic::method::LIMITS,
    )
    .unwrap()
}

async fn coordinator_write(
    pic: &PocketIc,
    target: CanisterId,
    caller: CanisterId,
) -> Result<(Principal, Principal), SessionReadRefusal> {
    write_result(
        &pic.update_call(target, caller, "coordinate_write", write_request(None))
            .await
            .unwrap(),
    )
}

fn project_write_request(gate: Option<CanisterId>) -> Vec<u8> {
    enrollment_request(ic_wire::method_id("project_write"), &gate)
}

async fn exercise_project_guard(
    pic: &PocketIc,
    target: CanisterId,
    owner: CanisterId,
    other: CanisterId,
    read_only: CanisterId,
) {
    use canic_auth_witness::ProjectError;
    let invoke = async |caller, method: &str| {
        let frame = |direction| canic::method::Frame {
            method: ic_wire::method_id(method),
            direction,
        };
        let limits = canic::method::LIMITS;
        let request =
            canic::method::encode_frame(&(), frame(ic_wire::Direction::Request), limits).unwrap();
        let reply = if method == "project_count" {
            pic.query_call(target, caller, method, request).await
        } else {
            pic.update_call(target, caller, method, project_write_request(None))
                .await
        }?;
        Ok::<_, ic_testkit::pocket_ic::RejectResponse>(
            canic::method::decode_frame::<Result<u32, ProjectError>>(
                &reply,
                frame(ic_wire::Direction::Response),
                limits,
            )
            .unwrap(),
        )
    };
    assert_eq!(invoke(owner, "project_count").await.unwrap(), Ok(0));
    assert_eq!(invoke(owner, "project_write").await.unwrap(), Ok(1));
    for method in ["project_count", "project_write"] {
        assert_eq!(
            invoke(other, method).await.unwrap(),
            Err(ProjectError::Forbidden)
        );
        let refused = invoke(CanisterId::anonymous(), method).await.unwrap_err();
        assert!(
            refused.reject_message.contains("user authorization"),
            "{refused:?}"
        );
    }
    let refused = invoke(read_only, "project_write").await.unwrap_err();
    assert!(
        refused.reject_message.contains("ScopeRejected"),
        "{refused:?}"
    );
    assert_eq!(invoke(owner, "project_count").await.unwrap(), Ok(1));
}

#[tokio::test]
async fn replacement_preserves_subject_and_fences_old_keys_across_upgrades() {
    let f = fixture(false).await;
    let pic = f.owner.client();
    let target = pic
        .create_canister_with_settings(Some(f.installer), None)
        .await;
    pic.add_cycles(target, 3_000_000_000_000).await;
    let wasm = std::fs::read(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/auth/stable.wasm"),
    )
    .unwrap();
    let now = pic.get_time().await.as_nanos_since_unix_epoch();
    let original = grant(target, now);
    let init = Install {
        root: Principal::from_slice(f.root.as_slice()),
        issuer: original.issuer,
        audience: original.audience.application_id,
        network: original.audience.canonical_network_id,
        role: "user".into(),
        pool_enrollment: false,
        limits: LimitsPolicy {
            default_session_secs: 60,
            max_session_secs: 300,
            max_proof_ttl_ns: 60 * SECOND,
            max_sessions: None,
            max_admitted_logins: None,
        },
        application: vec![],
    };
    pic.install_canister(
        target,
        wasm.clone(),
        init.encode().unwrap(),
        Some(f.installer),
    )
    .await;
    let configure = pic
        .update_call(
            f.root,
            f.installer,
            "change_auth_access",
            enrollment_request(
                enrollment::CHANGE_ACCESS,
                &enrollment::AccessChange::Grant(original.clone()),
            ),
        )
        .await
        .unwrap();
    enrollment_response::<Result<(), enrollment::Error>>(enrollment::CHANGE_ACCESS, &configure)
        .unwrap();
    receiver_refresh(pic, target, f.installer).await.unwrap();
    pic.advance_time(Duration::from_secs(3)).await;
    pic.tick().await;
    let (browser, proof) = input(now);
    let old = EstablishSession::encode_request(&proof).unwrap();
    let user = admit(pic, target, browser, &old).await.unwrap().subject;
    let key = SigningKey::from_bytes(&[41; 32]);
    let rotate = enrollment::Replacement {
        previous: original.clone(),
        generation: 1,
        key: key.verifying_key().to_bytes(),
        expires_at_ns: original.expires_at_ns,
    };
    let replace = async |input: &enrollment::Replacement| {
        let bytes = pic
            .update_call(
                f.root,
                f.installer,
                "change_auth_access",
                enrollment_request(
                    enrollment::CHANGE_ACCESS,
                    &enrollment::AccessChange::Replace(input.clone()),
                ),
            )
            .await
            .unwrap();
        enrollment_response::<Result<(), enrollment::Error>>(enrollment::CHANGE_ACCESS, &bytes)
    };
    assert!(
        pic.update_call(
            f.root,
            browser,
            "change_auth_access",
            enrollment_request(
                enrollment::CHANGE_ACCESS,
                &enrollment::AccessChange::Replace(rotate.clone())
            )
        )
        .await
        .is_err()
    );
    replace(&rotate).await.unwrap();
    canic_qualification::upgrade_stopped(
        pic,
        f.root,
        f.root_wasm.clone(),
        vec![],
        Some(f.installer),
    )
    .await
    .unwrap();
    replace(&rotate).await.unwrap();
    canic_qualification::upgrade_stopped(pic, target, wasm.clone(), vec![], Some(f.installer))
        .await
        .unwrap();
    receiver_refresh(pic, target, f.installer).await.unwrap();
    assert!(read(pic, target, browser).await.is_err());
    assert!(admit(pic, target, browser, &old).await.is_err());
    pic.advance_time(Duration::from_secs(3)).await;
    pic.tick().await;
    let time = pic.get_time().await.as_nanos_since_unix_epoch();
    let (next, proof) = credential::signed_by(
        &key,
        time,
        [10; 32],
        1,
        original.issuer,
        Principal::from_slice(&[2]),
        &["read"],
        Some(b"qualification-binding"),
    );
    assert_eq!(
        admit(
            pic,
            target,
            next,
            &EstablishSession::encode_request(&proof).unwrap()
        )
        .await
        .unwrap()
        .subject,
        user
    );
    let (unrelated, unrelated_proof) = credential::signed_by(
        &key,
        time,
        [11; 32],
        1,
        Principal::from_slice(&[99]),
        Principal::from_slice(&[2]),
        &["read"],
        Some(b"qualification-binding"),
    );
    assert!(
        admit(
            pic,
            target,
            unrelated,
            &EstablishSession::encode_request(&unrelated_proof).unwrap()
        )
        .await
        .is_err()
    );
    let logged_out = pic
        .update_call(
            target,
            next,
            "canic_logout_portable_session",
            Logout::encode_request(&()).unwrap(),
        )
        .await
        .unwrap();
    assert!(matches!(
        Logout::decode_response(&logged_out).unwrap(),
        LogoutResult::Revoked(_)
    ));
    assert!(
        admit(
            pic,
            target,
            next,
            &EstablishSession::encode_request(&proof).unwrap()
        )
        .await
        .is_err()
    );
    let mut renewed = rotate.clone();
    renewed.previous.key = rotate.key;
    renewed.key = original.key;
    renewed.generation = 2;
    assert_eq!(replace(&renewed).await, Err(enrollment::Error::Conflict));
    renewed.key = rotate.key;
    renewed.expires_at_ns += 1200 * SECOND;
    pic.advance_time(Duration::from_secs(601)).await;
    pic.tick().await;
    replace(&renewed).await.unwrap();
    assert!(read(pic, target, next).await.is_err());
    receiver_refresh(pic, target, f.installer).await.unwrap();
    assert!(read(pic, target, next).await.is_err());
    pic.advance_time(Duration::from_secs(3)).await;
    pic.tick().await;
    let (renewed_browser, fresh_proof) = credential::signed_by(
        &key,
        pic.get_time().await.as_nanos_since_unix_epoch(),
        [12; 32],
        2, // Fresh device slot. Slot one retains the logged-out login.
        original.issuer,
        Principal::from_slice(&[2]),
        &["read"],
        Some(b"qualification-binding"),
    );
    assert_eq!(
        admit(
            pic,
            target,
            renewed_browser,
            &EstablishSession::encode_request(&fresh_proof).unwrap()
        )
        .await
        .unwrap()
        .subject,
        user
    );
    assert_eq!(replace(&rotate).await, Err(enrollment::Error::Conflict));
    let mut current = renewed.previous.clone();
    current.expires_at_ns = renewed.expires_at_ns;
    let revoked = pic
        .update_call(
            f.root,
            f.installer,
            "change_auth_access",
            enrollment_request(
                enrollment::CHANGE_ACCESS,
                &enrollment::AccessChange::Revoke(current.clone()),
            ),
        )
        .await
        .unwrap();
    enrollment_response::<Result<(), enrollment::Error>>(enrollment::CHANGE_ACCESS, &revoked)
        .unwrap();
    assert_eq!(replace(&renewed).await, Err(enrollment::Error::Conflict));
    f.close().await;
}

#[tokio::test]
async fn named_service_reopens_local_topology_and_admin_membership() {
    use canic::{
        method::{Contract, Frame, LIMITS},
        topology::directory::{
            DbService, Delivery, Directory, Hop, ReceiveDirectory, Service, ServiceInstall,
        },
    };
    use ic_wire::Direction;
    let f = fixture(false).await;
    let pic = f.owner.client();
    let target = pic.create_canister_with_settings(Some(f.root), None).await;
    pic.add_cycles(target, 3_000_000_000_000).await;
    let wasm = std::fs::read(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/auth/named-service.wasm"),
    )
    .unwrap();
    let now = pic.get_time().await.as_nanos_since_unix_epoch();
    let mut grant = grant(target, now);
    grant.grant.scopes = auth_wire::List::new(
        ["admin", "read"]
            .map(|v| auth_wire::Text::new(v.into()).unwrap())
            .to_vec(),
    )
    .unwrap();
    let args = Install {
        root: Principal::from_slice(f.root.as_slice()),
        issuer: grant.issuer,
        audience: grant.audience.application_id,
        network: grant.audience.canonical_network_id,
        role: "user".into(),
        pool_enrollment: false,
        limits: LimitsPolicy {
            default_session_secs: 60,
            max_session_secs: 300,
            max_proof_ttl_ns: 60 * SECOND,
            max_sessions: None,
            max_admitted_logins: None,
        },
        application: ServiceInstall {
            name: "directory".into(),
            canister_type: "directory".into(),
            hub_operator: None,
            funding_operator: None,
            application: DbService {
                nonce: [1; 16],
                issuer_key: KEY,
            }
            .encode()
            .unwrap(),
        }
        .encode()
        .unwrap(),
    }
    .encode()
    .unwrap();
    pic.install_canister(target, wasm.clone(), args, Some(f.root))
        .await;
    let registry = Principal::from_slice(f.target.as_slice());
    let delivery = Delivery {
        directory: Directory {
            revision: 1,
            services: vec![Service {
                name: "registry".into(),
                canister_type: "registry".into(),
                canister: registry,
            }],
        },
        backup_timing: None,
        path: vec![Hop {
            shard_pool: None,
            canister: Principal::from_slice(target.as_slice()),
            canister_type: "directory".into(),
            generation: [5; 32],
        }],
    };
    let reply = pic
        .update_call(
            target,
            f.root,
            ReceiveDirectory::NAME,
            ReceiveDirectory::encode_request(&delivery).unwrap(),
        )
        .await
        .unwrap();
    ReceiveDirectory::decode_reply(&reply).unwrap().unwrap();
    let reply = pic
        .update_call(
            f.root,
            f.installer,
            "change_auth_access",
            enrollment_request(
                enrollment::CHANGE_ACCESS,
                &enrollment::AccessChange::Grant(grant.clone()),
            ),
        )
        .await
        .unwrap();
    enrollment_response::<Result<(), enrollment::Error>>(enrollment::CHANGE_ACCESS, &reply)
        .unwrap();
    receiver_refresh(pic, target, f.root).await.unwrap();
    pic.advance_time(Duration::from_secs(3)).await;
    let (browser, credential) = credential::signed(
        now,
        4,
        0,
        grant.issuer,
        Principal::from_slice(&[2]),
        &["admin", "read"],
    );
    admit(
        pic,
        target,
        browser,
        &EstablishSession::encode_request(&credential).unwrap(),
    )
    .await
    .unwrap();
    let frame = |method: &str, direction| Frame {
        method: ic_wire::method_id(method),
        direction,
    };
    let remote = Principal::from_slice(f.root.as_slice());
    let input =
        canic::method::encode_frame(&remote, frame("set_member", Direction::Request), LIMITS)
            .unwrap();
    assert!(
        pic.update_call(target, f.installer, "set_member", input.clone())
            .await
            .is_err()
    );
    pic.update_call(target, browser, "set_member", input)
        .await
        .unwrap();
    let check = async || {
        let input =
            canic::method::encode_frame(&(), frame("registries", Direction::Request), LIMITS)
                .unwrap();
        let reply = pic
            .query_call(target, CanisterId::anonymous(), "registries", input)
            .await
            .unwrap();
        assert_eq!(
            canic::method::decode_frame::<(Option<Principal>, Vec<u8>)>(
                &reply,
                frame("registries", Direction::Response),
                LIMITS
            )
            .unwrap(),
            (Some(registry), remote.as_slice().to_vec())
        );
    };
    check().await;
    canic_qualification::upgrade_stopped(pic, target, wasm, vec![], Some(f.root))
        .await
        .unwrap();
    check().await;
    f.close().await;
}
