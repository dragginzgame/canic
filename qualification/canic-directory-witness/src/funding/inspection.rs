use canic::{
    funding::ObserveChildFunding,
    inspection::{Declaration, FrameLimits, Schemas, inventory},
    method::Contract,
};
use canic_management::funding::{Request, Watch};
use canic_management_protocol::stored::{ConfigureChildFunding, StopChildFunding};
use serde_json::Value;

fn mounted<C: Contract>() -> (Value, Value) {
    let d = inventory::iter::<Declaration>
        .into_iter()
        .find(|d| d.module == "canic_directory_witness::funding" && d.name == C::NAME)
        .expect(C::NAME);
    assert_eq!((d.mode, d.id), ("update", C::ID));
    for (reported, limits) in [(d.request_limits, C::REQUEST), (d.reply_limits, C::REPLY)] {
        assert_eq!(
            reported,
            FrameLimits {
                bytes: limits.bytes,
                allocation: limits.allocation,
                nodes: limits.nodes,
                depth: limits.depth,
            }
        );
    }
    let schemas = Schemas::default();
    (
        (d.request)(&schemas).unwrap().schema,
        (d.reply)(&schemas).unwrap().schema,
    )
}

fn resolve<'a>(graph: &'a Value, mut node: &'a Value) -> &'a Value {
    while node["k"] == "ref" {
        node = &graph[node["name"].as_str().unwrap()];
    }
    node
}

fn body(graph: &Value) -> &Value {
    resolve(graph, &graph["Root"]["items"][0])
}

fn fields(record: &Value) -> Vec<&str> {
    assert_eq!(record["k"], "record");
    record["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect()
}

#[test]
fn mounted_funding_contracts() {
    let (grant, configured) = mounted::<ConfigureChildFunding>();
    assert_eq!(
        fields(body(&grant)),
        [
            "parent",
            "child",
            "component",
            "below_cycles",
            "amount_cycles",
            "budget_cycles",
            "expires_at_ns"
        ]
    );
    let (_, stopped) = mounted::<StopChildFunding>();
    assert_eq!(configured, stopped);
    let (_, paid) = mounted::<Request>();
    let (_, watched) = mounted::<Watch>();
    let errors = resolve(&configured, &body(&configured)["err"]);
    for reply in [&configured, &paid, &watched] {
        assert_eq!(body(reply)["k"], "result");
        assert_eq!(resolve(reply, &body(reply)["err"]), errors);
    }
    assert_eq!(
        fields(resolve(&configured, &body(&configured)["ok"])),
        [
            "charged_cycles",
            "attempts",
            "issued",
            "refund_cycles",
            "closed"
        ]
    );
    assert_eq!(
        resolve(&paid, &body(&paid)["ok"]),
        &serde_json::json!({"k":"u","bits":64})
    );
    assert_eq!(resolve(&watched, &body(&watched)["ok"])["k"], "unit");
    let tags = [
        "Unauthorized",
        "UnknownChild",
        "InvalidApproval",
        "ApprovalConflict",
        "Expired",
        "Capacity",
        "ParentUnavailable",
        "GenerationMismatch",
        "InvalidSequence",
        "Closed",
        "PaymentPending",
        "AboveThreshold",
        "BudgetExhausted",
        "InsufficientCycles",
        "DepositRefunded",
        "CallNotSubmitted",
        "ReplyUnconfirmed",
        "CustodyOccupied",
    ];
    let variants = errors["variants"].as_array().unwrap();
    assert_eq!(variants.len(), tags.len());
    for (id, tag) in tags.iter().enumerate() {
        assert_eq!(
            variants[id],
            serde_json::json!({"id":id,"name":tag,"value":{"k":"unit"}})
        );
    }
    let (_, observed) = mounted::<ObserveChildFunding>();
    assert_eq!(body(&observed)["k"], "option");
    let report = resolve(&observed, &body(&observed)["item"]);
    assert_eq!(
        fields(report),
        [
            "payer",
            "child",
            "unavailable_through",
            "unresolved",
            "receipts"
        ]
    );
    let receipts = resolve(&observed, &report["fields"][4]["value"]);
    assert_eq!(receipts["k"], "list");
    assert_eq!(
        fields(resolve(&observed, &receipts["item"])),
        ["sequence", "confirmed_at_ns", "amount_cycles"]
    );
}
