//! Direct service replenishment keeps one lifetime budget through retries.
use super::*;
use canic::{
    funding::{FundingReceipts, ObserveChildFunding},
    method::Contract,
};
use stored::{ChildFunding, ChildFundingStatus, ConfigureChildFunding, StopChildFunding};

async fn receipts(payer: &Client<'_>, caller: CanisterId) -> Option<FundingReceipts> {
    Client {
        pic: payer.pic,
        id: payer.id,
        operator: caller,
    }
    .update(
        ObserveChildFunding::NAME,
        ObserveChildFunding::ID,
        &(),
        ObserveChildFunding::REPLY,
    )
    .await
}

pub(super) async fn exercise(root: &Client<'_>, target: CanisterId, sibling: CanisterId) {
    let pic = root.pic;
    let amount = 100_000_000_000;
    let rule = ChildFunding {
        parent: root.id.to_text().parse().unwrap(),
        child: target.to_text().parse().unwrap(),
        component: "project_hub".into(),
        below_cycles: u64::MAX,
        amount_cycles: amount,
        budget_cycles: 2 * amount,
        expires_at_ns: pic.get_time().await.as_nanos_since_unix_epoch() + 600_000_000_000,
    };
    for old_frame in [
        ConfigureChildFunding::encode_request(&rule).unwrap(),
        StopChildFunding::encode_request(&rule.child).unwrap(),
    ] {
        assert!(
            pic.update_call(
                root.id,
                root.operator,
                stored::ChangeChildFunding::NAME,
                old_frame
            )
            .await
            .is_err()
        );
    }
    let configure = async |r: &ChildFunding| {
        root.update::<_, Result<ChildFundingStatus, stored::FundingError>>(
            stored::ChangeChildFunding::NAME,
            stored::ChangeChildFunding::ID,
            &stored::ChildFundingChange::Configure(r.clone()),
            stored::ChangeChildFunding::REPLY,
        )
        .await
    };
    assert!(
        pic.update_call(
            root.id,
            sibling,
            stored::ChangeChildFunding::NAME,
            stored::ChangeChildFunding::encode_request(&stored::ChildFundingChange::Configure(
                rule.clone()
            ))
            .unwrap()
        )
        .await
        .is_err()
    );
    let mut wrong = rule.clone();
    wrong.child = sibling.to_text().parse().unwrap();
    assert!(configure(&wrong).await.is_err());
    let before = pic.cycle_balance(target).await;
    let sibling_before = pic.cycle_balance(sibling).await;
    assert_eq!(
        configure(&rule).await.unwrap(),
        ChildFundingStatus::default()
    );
    for _ in 0..20 {
        pic.tick().await;
    }
    let first = configure(&rule).await.unwrap();
    assert_eq!(
        (first.attempts, first.charged_cycles, first.refund_cycles),
        (1, amount, Some(0))
    );
    assert!(pic.cycle_balance(target).await > before);
    assert!(pic.cycle_balance(sibling).await <= sibling_before);
    let mut changed = rule.clone();
    changed.budget_cycles *= 2;
    assert!(configure(&changed).await.is_err());
    for _ in 0..2 {
        pic.advance_time(Duration::from_secs(61)).await;
        for _ in 0..20 {
            pic.tick().await;
        }
    }
    let spent = configure(&rule).await.unwrap();
    assert_eq!(
        (spent.attempts, spent.charged_cycles),
        (2, rule.budget_cycles)
    );
    assert!(!spent.issued);
    let history = receipts(root, target).await.unwrap();
    assert_eq!((history.payer, history.child), (rule.parent, rule.child));
    assert_eq!((history.unavailable_through, history.unresolved), (0, None));
    assert_eq!(
        history
            .receipts
            .iter()
            .map(|r| (r.sequence, r.amount_cycles))
            .collect::<Vec<_>>(),
        [(1, amount), (2, amount)]
    );
    assert!(history.receipts[0].confirmed_at_ns < history.receipts[1].confirmed_at_ns);
    assert_eq!(receipts(root, sibling).await, None);
    canic_qualification::upgrade_stopped(
        pic,
        root.id,
        std::fs::read(artifacts().join("root.wasm")).unwrap(),
        vec![],
        Some(root.operator),
    )
    .await
    .unwrap();
    assert_eq!(receipts(root, target).await.unwrap(), history);
    assert_eq!(configure(&rule).await.unwrap(), spent);
    let closed = root
        .update::<_, Result<ChildFundingStatus, stored::FundingError>>(
            stored::ChangeChildFunding::NAME,
            stored::ChangeChildFunding::ID,
            &stored::ChildFundingChange::Stop(rule.child),
            stored::ChangeChildFunding::REPLY,
        )
        .await
        .unwrap();
    assert!(closed.closed);
    assert_eq!(configure(&rule).await.unwrap(), closed);
}

pub(super) async fn application_parent(
    root: &Client<'_>,
    parent: CanisterId,
    child: CanisterId,
    component: &str,
) {
    let pic = root.pic;
    let amount = 100_000_000_000;
    let rule = ChildFunding {
        parent: parent.to_text().parse().unwrap(),
        child: child.to_text().parse().unwrap(),
        component: component.into(),
        below_cycles: u64::try_from(pic.cycle_balance(child).await).unwrap() + 4 * amount,
        amount_cycles: amount,
        budget_cycles: amount * 3,
        expires_at_ns: pic.get_time().await.as_nanos_since_unix_epoch() + 600_000_000_000,
    };
    let payer = Client {
        pic,
        id: parent,
        operator: root.operator,
    };
    let configure = async |r: &ChildFunding| {
        payer
            .update::<_, Result<ChildFundingStatus, stored::FundingError>>(
                ConfigureChildFunding::NAME,
                ConfigureChildFunding::ID,
                r,
                ConfigureChildFunding::REPLY,
            )
            .await
    };
    let mut wrong = rule.clone();
    wrong.child = root.id.to_text().parse().unwrap();
    assert!(configure(&wrong).await.is_err());
    let outsider = Client {
        pic,
        id: parent,
        operator: root.operator,
    };
    let request = async |client: &Client<'_>, seq: u64| {
        client
            .update::<_, Result<u64, stored::FundingError>>(
                "request_child_funding",
                ic_wire::method_id("request_child_funding"),
                &(seq, 1_u128),
                canic::method::LIMITS,
            )
            .await
    };
    assert_eq!(
        request(&outsider, 1).await,
        Err(stored::FundingError::UnknownChild)
    );
    let before = pic.cycle_balance(child).await;
    let parent_before = pic.cycle_balance(parent).await;
    assert_eq!(
        configure(&rule).await.unwrap(),
        ChildFundingStatus::default()
    );
    let unauthorized = Client {
        pic,
        id: parent,
        operator: root.id,
    };
    assert_eq!(
        unauthorized
            .update::<_, Result<ChildFundingStatus, stored::FundingError>>(
                ConfigureChildFunding::NAME,
                ConfigureChildFunding::ID,
                &rule,
                ConfigureChildFunding::REPLY
            )
            .await,
        Err(stored::FundingError::Unauthorized)
    );
    let advance = async || {
        pic.advance_time(Duration::from_secs(61)).await;
        for _ in 0..25 {
            pic.tick().await;
        }
    };
    advance().await;
    let paid = configure(&rule).await.unwrap();
    assert_eq!(
        (paid.attempts, paid.charged_cycles, paid.refund_cycles),
        (1, amount, Some(0))
    );
    assert!(
        pic.cycle_balance(child).await > before && pic.cycle_balance(parent).await < parent_before
    );
    let client = Client {
        pic,
        id: parent,
        operator: child,
    };
    let first = receipts(&payer, child).await.unwrap();
    assert_eq!(first.receipts.len(), 1);
    assert_eq!(
        (first.receipts[0].sequence, first.receipts[0].amount_cycles),
        (1, amount)
    );
    assert_eq!(receipts(&payer, root.operator).await, None);
    assert_eq!(request(&client, 1).await, Ok(1));
    assert_eq!(receipts(&payer, child).await.unwrap(), first);
    assert_eq!(configure(&rule).await.unwrap(), paid);
    let wasm = std::fs::read(artifacts().join("directory.wasm")).unwrap();
    canic_qualification::upgrade_stopped(pic, parent, wasm.clone(), vec![], Some(root.id))
        .await
        .unwrap();
    canic_qualification::upgrade_stopped(pic, child, wasm, vec![], Some(root.id))
        .await
        .unwrap();
    advance().await;
    let second = configure(&rule).await.unwrap();
    assert_eq!((second.attempts, second.charged_cycles), (2, 2 * amount));
    let history = receipts(&payer, child).await.unwrap();
    assert_eq!(history.receipts.len(), 2);
    assert_eq!(history.receipts[0], first.receipts[0]);
    assert_eq!(history.receipts[1].sequence, 2);
    // A changed controller set invalidates Root's balance witness, even below threshold.
    pic.set_controllers(child, Some(root.id), vec![root.id, root.operator])
        .await
        .unwrap();
    assert_eq!(
        request(&client, 3).await,
        Err(stored::FundingError::GenerationMismatch)
    );
    assert_eq!(configure(&rule).await.unwrap(), second);
    pic.set_controllers(child, Some(root.id), vec![root.id])
        .await
        .unwrap();
    // External funding lifts the child's balance above its trigger.
    pic.add_cycles(child, u128::from(8 * amount)).await;
    assert_eq!(
        request(&client, 3).await,
        Err(stored::FundingError::AboveThreshold)
    );
    assert_eq!(receipts(&payer, child).await.unwrap(), history);
    advance().await;
    assert_eq!(configure(&rule).await.unwrap(), second);
    let closed = payer
        .update::<_, Result<ChildFundingStatus, stored::FundingError>>(
            StopChildFunding::NAME,
            StopChildFunding::ID,
            &rule.child,
            StopChildFunding::REPLY,
        )
        .await
        .unwrap();
    advance().await;
    assert!(closed.closed);
    assert_eq!(request(&client, 3).await, Err(stored::FundingError::Closed));
    assert_eq!(configure(&rule).await.unwrap(), closed);
    assert!(request(&client, 3).await.is_err());
    assert_eq!(receipts(&payer, child).await.unwrap(), history);
}
