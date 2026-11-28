//! Two disposable instances distinguish local handler work from callee work.
mod actor {
    thread_local! { static PENDING: std::cell::Cell<u32> = const { std::cell::Cell::new(0) }; }
    use super::{protocol, work};
    use canic::update;
    include!("handlers.rs");
}

fn work(units: u8) {
    for i in 0..u32::from(units) * 1024 {
        std::hint::black_box(i);
    }
}

mod protocol {
    use canic::method_descriptor as update;
    include!("handlers.rs");
}
