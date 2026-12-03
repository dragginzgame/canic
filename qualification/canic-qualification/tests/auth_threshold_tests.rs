//! Installed management signer using a local threshold-key subnet.
use super::*;
use auth_issuer_tests as login;
use canic::auth::{
    install::{Install, LimitsPolicy},
    issuer::{self, Refusal},
};

async fn key_call(
    f: &Fixture,
    name: &str,
    input: &impl serde::Serialize,
) -> Result<[u8; 32], Refusal> {
    let method = ic_wire::method_id(name);
    let frame = |direction| canic::method::Frame { method, direction };
    let request = canic::method::encode_frame(
        input,
        frame(ic_wire::Direction::Request),
        canic::method::LIMITS,
    )
    .unwrap();
    let reply = f
        .owner
        .client()
        .update_call(f.target, f.installer, name, request)
        .await
        .unwrap();
    canic::method::decode_frame(
        &reply,
        frame(ic_wire::Direction::Response),
        canic::method::LIMITS,
    )
    .unwrap()
}

#[tokio::test]
async fn threshold_credentials_reopen_rotate_and_obey_the_approved_fee() {
    let mut f = fixture_with_builder(
        false,
        Duration::from_secs(180),
        PocketIcBuilder::new()
            .with_application_subnet()
            .with_fiduciary_subnet(),
    )
    .await;
    let pic = f.owner.client();
    f.target = pic
        .create_canister_on_subnet(
            Some(f.root),
            None,
            pic.topology().await.get_app_subnets()[0],
        )
        .await;
    pic.add_cycles(f.target, 30_000_000_000_000).await;
    let wasm = std::fs::read(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/auth/threshold.wasm"),
    )
    .expect("build threshold issuer witness");
    let now = pic.get_time().await.as_nanos_since_unix_epoch();
    let mut approved = grant(f.target, now);
    approved.issuer = login::principal(f.target);
    let input = Install {
        root: login::principal(f.root),
        issuer: approved.issuer,
        audience: approved.audience.application_id,
        network: approved.audience.canonical_network_id,
        role: "user".into(),
        pool_enrollment: false,
        limits: LimitsPolicy {
            default_session_secs: 60,
            max_session_secs: 300,
            max_proof_ttl_ns: 60 * SECOND,
            max_admitted_logins: None,
            max_sessions: None,
        },
        application: f.installer.as_slice().to_vec(),
    }
    .encode()
    .unwrap();
    pic.install_canister(f.target, wasm.clone(), input, Some(f.root))
        .await;
    let select = async |generation: u64, cap: u128| {
        key_call(
            &f,
            "select_threshold_key",
            &(generation, "key_1".to_string(), cap),
        )
        .await
    };
    let cap = 1_000_000_000_000u128;
    let key = select(0, cap).await.unwrap();
    approved.key = key;
    let response = pic
        .update_call(
            f.root,
            f.installer,
            "change_auth_access",
            enrollment_request(
                enrollment::CHANGE_ACCESS,
                &enrollment::AccessChange::Grant(approved.clone()),
            ),
        )
        .await
        .unwrap();
    enrollment_response::<Result<(), enrollment::Error>>(enrollment::CHANGE_ACCESS, &response)
        .unwrap();
    receiver_refresh(pic, f.target, f.root).await.unwrap();
    let issue = login::request(1);
    let first = login::call(&f, login::account(), issuer::ISSUE, &issue)
        .await
        .unwrap();
    assert_eq!(login::verified_claims(&first, &key).issuer, approved.issuer);
    assert_eq!(
        login::call(&f, login::account(), issuer::ISSUE, &issue)
            .await
            .unwrap(),
        first
    );
    let issuer::Status::Issued { credential, .. } = first else {
        panic!("issued credential")
    };
    let initial = SessionInput {
        credential,
        scopes: auth_wire::List::new(issue.grants.as_slice()[0].scopes.as_slice().to_vec())
            .unwrap(),
        ttl_secs: Some(30),
    };
    pic.advance_time(Duration::from_secs(3)).await;
    let original_session = auth_single_root_tests::admit(
        pic,
        f.target,
        login::browser(&issue),
        &EstablishSession::encode_request(&initial).unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(original_session.issuer, approved.issuer);
    canic_qualification::upgrade_stopped(pic, f.target, wasm, vec![], Some(f.root))
        .await
        .unwrap();
    let device = login::browser(&issue);
    let renew = login::renew(&issue, 1);
    assert_eq!(select(1, cap).await, Err(Refusal::Unavailable));
    assert_eq!(
        login::call(&f, device, issuer::RENEW, &renew).await,
        Err(Refusal::Unavailable)
    );
    assert_eq!(
        key_call(&f, "reopen_threshold_key", &()).await.unwrap(),
        key
    );
    let renewed = login::call(&f, device, issuer::RENEW, &renew)
        .await
        .unwrap();
    assert_eq!(
        login::verified_claims(&renewed, &key).browser_public_key,
        issue.browser_public_key
    );
    let second = select(1, cap).await.unwrap();
    assert_ne!(second, key);
    assert_eq!(select(1, cap).await, Err(Refusal::Conflict));
    let mut other = login::request(3);
    other.login_id = [3; 32];
    other.epoch = login::observe(&f).await.epoch;
    other.login_epoch = other.epoch;
    other.browser_public_key = SigningKey::from_bytes(&[12; 32]).verifying_key().to_bytes();
    let rotated = login::call(&f, login::account(), issuer::ISSUE, &other)
        .await
        .unwrap();
    assert_eq!(
        login::verified_claims(&rotated, &second).browser_public_key,
        other.browser_public_key
    );
    let issuer::Status::Issued { credential, .. } = rotated else {
        panic!("rotated credential")
    };
    let admission = SessionInput {
        credential,
        scopes: auth_wire::List::new(other.grants.as_slice()[0].scopes.as_slice().to_vec())
            .unwrap(),
        ttl_secs: Some(30),
    };
    let frame = EstablishSession::encode_request(&admission).unwrap();
    let browser = login::browser(&other);
    receiver_refresh(pic, f.target, f.root).await.unwrap();
    pic.advance_time(Duration::from_secs(3)).await;
    assert!(
        auth_single_root_tests::admit(pic, f.target, browser, &frame)
            .await
            .is_err()
    );
    let replacement = enrollment::Replacement {
        previous: approved.clone(),
        generation: 1,
        key: second,
        expires_at_ns: approved.expires_at_ns,
    };
    let reply = pic
        .update_call(
            f.root,
            f.installer,
            "change_auth_access",
            enrollment_request(
                enrollment::CHANGE_ACCESS,
                &enrollment::AccessChange::Replace(replacement.clone()),
            ),
        )
        .await
        .unwrap();
    enrollment_response::<Result<(), enrollment::Error>>(enrollment::CHANGE_ACCESS, &reply)
        .unwrap();
    receiver_refresh(pic, f.target, f.root).await.unwrap();
    pic.advance_time(Duration::from_secs(3)).await;
    assert_eq!(
        auth_single_root_tests::admit(pic, f.target, browser, &frame)
            .await
            .unwrap()
            .subject,
        login::principal(login::account())
    );
    select(2, 0).await.unwrap();
    other.operation_id = [4; 32];
    other.login_id = [4; 32];
    other.browser_public_key = SigningKey::from_bytes(&[13; 32]).verifying_key().to_bytes();
    assert_eq!(
        login::call(&f, login::account(), issuer::ISSUE, &other).await,
        Err(Refusal::Capacity)
    );
    assert_eq!(
        login::call(
            &f,
            login::account(),
            issuer::RECONCILE,
            &login::lookup(&other)
        )
        .await
        .unwrap(),
        issuer::Status::Unresolved
    );
    assert_eq!(login::observe(&f).await.signatures, 3);
    f.close().await;
}
