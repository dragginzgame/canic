// remote_work
// Spend the selected number of bounded work units in the receiving canister.
// limits : default
#[update]
pub(super) fn remote_work(units: u8) {
    work(units);
}

// measured
// Exercise an immediate error, an awaited return, or a trap after the callback.
// guard  : controller
// limits : default
#[update(guard = canic::guard::require_controller)]
pub(super) async fn measured(input: (String, u8, u8, u8, bool)) -> Result<u32, u8> {
    let (peer, before, remote, after, trap) = input;
    let Ok(peer) = peer.parse() else {
        return Err(1);
    };
    work(before);
    let pending = PENDING.get() + 1;
    PENDING.set(pending);
    let reply = canic::method::call::<protocol::remote_work>(peer, 10, &remote)
        .await
        .map_err(|_| 2);
    PENDING.set(PENDING.get() - 1);
    reply?;
    work(after);
    if trap {
        ic_platform_runtime::system::trap("qualification callback trap");
    }
    Ok(pending)
}
