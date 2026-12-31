//! The shared core with no UI: connect, monitor, and wake nothing. Its CPU is the floor both
//! apps share, so `busy - ingest` is what each UI layer costs.

use std::sync::Arc;

fn main() {
    let options = spike_core::Options::from_args();
    let core = spike_core::Core::start(Arc::new(|| {}));
    options.apply(&core);
    loop {
        std::thread::park();
    }
}
