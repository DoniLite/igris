//! A peer API served in the background, for tests.

use super::{Identity, PeerState, router, serve, server_config};
use std::path::Path;
use std::sync::Arc;

/// The address, the shutdown handle, and the serving thread.
pub(crate) type Serving = (
    String,
    Arc<tokio::sync::Notify>,
    std::thread::JoinHandle<()>,
);

pub(crate) fn serve_state(identity: &Identity, registry_path: &Path, state: PeerState) -> Serving {
    let tls = server_config(identity, registry_path).expect("tls");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    listener.set_nonblocking(true).expect("nonblocking");
    let address = listener.local_addr().expect("address").to_string();
    let shutdown = Arc::new(tokio::sync::Notify::new());
    let stop = shutdown.clone();
    let handle = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("runtime");
        runtime.block_on(async move {
            let listener = tokio::net::TcpListener::from_std(listener).expect("listener");
            serve(listener, tls, router(state), stop).await;
        });
    });
    (address, shutdown, handle)
}
