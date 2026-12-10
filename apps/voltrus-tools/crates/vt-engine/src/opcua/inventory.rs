//! Address-space inventory exports (`docs/opcua-inventory.md`): a session of their own signs in as
//! a client connection would, walks the address space from the Objects folder (Browse,
//! BrowseNext and batched Reads only: no writes, no subscriptions) and the file is written once
//! the walk is done. The app runs them through [`vt_protocol::Command::OpcuaInventory`]; the
//! `voltrus opcua inventory` command calls [`export`] directly.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use mt_opcua::OpcUaProtocolClient;
pub use mt_opcua::address::{is_portable, nsu_form, path_by_index, path_by_uri};
pub use mt_opcua::inventory::{
    DEFAULT_MAX_DEPTH, DEFAULT_MAX_NODES, Inventory, InventoryFormat, InventoryNode,
    InventoryOptions, InventoryProgress, MAX_DEPTH_LIMIT, MAX_NODES_LIMIT, access_words,
};
use vt_protocol::{
    OpcuaClientSpec, OpcuaInventoryEvent, OpcuaInventorySpec, OpcuaInventoryWritten,
    opcua_host_port,
};

use crate::emit::Emitter;

/// Longest the sign-in may take.
const CONNECT_WAIT: Duration = Duration::from_secs(15);

/// Sign in to the spec's server, walk its address space as `options` says, and sign out.
/// `progress` hears after every browse step; setting `cancel` stops the walk (`Err("Cancelled")`).
pub async fn export(
    client: &OpcuaClientSpec,
    options: &InventoryOptions,
    progress: &mut (dyn FnMut(InventoryProgress) + Send),
    cancel: &AtomicBool,
) -> Result<Inventory, String> {
    super::init_pki();
    if opcua_host_port(&client.endpoint).is_none() {
        return Err(format!(
            "“{}” is not an OPC UA endpoint (opc.tcp://host:port)",
            client.endpoint
        ));
    }
    OpcUaProtocolClient::prepare_certificate().await?;
    let mut session = OpcUaProtocolClient::new();
    tokio::time::timeout(
        CONNECT_WAIT,
        session.connect_as(
            super::client::config(client),
            &super::client::identity(client),
        ),
    )
    .await
    .map_err(|_| format!("{} did not answer within 15 s", client.endpoint))??;
    let walked = session
        .inventory(client.endpoint.trim(), options, progress, cancel)
        .await;
    session.close().await;
    walked
}

/// Write `inventory` to `path` as `format`: to a file beside it first, renamed over `path` once
/// it is whole, so a failed write never leaves half a file.
pub fn write(inventory: &Inventory, path: &Path, format: InventoryFormat) -> std::io::Result<()> {
    let text = inventory.to_format(format);
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("inventory");
    let partial = path.with_file_name(format!(".{name}.partial"));
    std::fs::write(&partial, text)?;
    std::fs::rename(&partial, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&partial);
    })
}

/// Read an inventory file (CSV or JSON) for browsing offline.
pub fn open(path: &Path) -> Result<Inventory, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("Cannot read {}: {error}", path.display()))?;
    Inventory::parse(&text)
}

/// The file format of `path`: `.json` is JSON, anything else CSV.
pub fn format_of(path: &Path) -> InventoryFormat {
    InventoryFormat::from_path(path).unwrap_or(InventoryFormat::Csv)
}

/// Answer a [`vt_protocol::Command::OpcuaInventory`] through `out`, ending with
/// [`OpcuaInventoryEvent::Done`] unless the task is aborted (then the engine reports it
/// cancelled). `cancel` is set when the task is aborted too, so a walk between steps stops.
pub(crate) async fn run(spec: OpcuaInventorySpec, cancel: Arc<AtomicBool>, out: Emitter) {
    let options = InventoryOptions {
        root: spec.root.clone(),
        max_depth: spec.max_depth,
        max_nodes: spec.max_nodes,
    };
    out.opcua_inventory(OpcuaInventoryEvent::Progress {
        nodes: 0,
        depth: 0,
        queued: 0,
    });
    let progress_out = out.clone();
    let mut progress = move |step: InventoryProgress| {
        progress_out.opcua_inventory(OpcuaInventoryEvent::Progress {
            nodes: step.nodes,
            depth: step.depth,
            queued: step.queued,
        });
    };
    let walked = export(&spec.client, &options, &mut progress, &cancel).await;
    if cancel.load(Ordering::Relaxed) {
        return;
    }
    let result = walked.and_then(|inventory| {
        let path = Path::new(&spec.path);
        write(&inventory, path, format_of(path))
            .map_err(|error| format!("Cannot write {}: {error}", spec.path))?;
        Ok(OpcuaInventoryWritten {
            path: spec.path.clone(),
            nodes: u32::try_from(inventory.nodes.len()).unwrap_or(u32::MAX),
            truncated: inventory.truncated,
        })
    });
    out.opcua_inventory(OpcuaInventoryEvent::Done {
        result,
        cancelled: false,
    });
}
