# OPC UA inventory and addresses

Two things that help when an OPC UA server is out of reach most of the time
(inside a plant network that blocks laptops, say) and when node ids change
from one server to the next.

## Addresses that survive a new namespace order

A server numbers its namespaces in its NamespaceArray. Another server, or
the same server after a new configuration, can number them differently, and
then `ns=3;s=Line1.Temp` points at another node, or at nothing. Voltrus Tools
accepts three forms wherever an OPC UA node is asked for: the browser's "Add
by address" field, saved connections, `voltrus read opcua --node`,
`voltrus browse opcua --node` and `--root` of the inventory.

| Form | Example | Stable? |
| --- | --- | --- |
| Node id, as the server prints it | `ns=2;s=Plant.Line1.Temp`, `i=2258` | No: the index can change |
| By namespace URI | `nsu=urn:voltrus:plant;s=Plant.Line1.Temp` | Yes |
| Browse path, namespaces by index | `/2:Plant/2:Line1/2:Temp` | No: the index can change |
| Browse path, namespaces by URI | `/{urn:voltrus:plant}Plant/{urn:voltrus:plant}Line1/{urn:voltrus:plant}Temp` | Yes |

- `nsu=`: the URI ends at the first `;` followed by `i=`, `s=`, `g=` or `b=`
  (a `;` inside the URI is written `%3B`).
- Browse paths start at the Objects folder with `/`, one segment per
  hierarchical reference (Organizes, HasComponent, HasProperty, ...). Each
  segment is a browse name: `2:Name` (namespace index), `{uri}Name`
  (namespace URI) or `Name` (namespace 0, the OPC UA namespace). In a name,
  `&` escapes the next character: `&/`, `&&`, `&{` and `&:`.
- When a session connects (and again at every reconnect) the client reads
  the NamespaceArray and turns `nsu=` ids into the current index, and browse
  paths into node ids with TranslateBrowsePathsToNodeIds. The log says what
  each became (`nsu=urn:voltrus:plant;s=Plant.Line1.Temp is ns=3;s=… on this
  server`).
- The connection keeps the address as you gave it, so a saved workspace
  still holds `nsu=…` or the path, not the index it resolved to.
- An unknown namespace URI is refused with the namespaces the server has; a
  path that leads nowhere is refused with the server's status.

In the address-space tree, right-click a node for **Copy node id**, **Copy as
nsu=…** and **Copy browse path** (the URI form). The inspector shows both
forms for the selected node with copy buttons.

## Inventory export

The app (the download button in the address-space header, a node's menu
"Export inventory from here…", or ⌘K "Export OPC UA inventory…") and the
command line (`voltrus opcua inventory <endpoint> -o <file>`, see
[cli.md](cli.md)) walk the address space from the Objects folder, or a root
you give, and write one row per node.

- Read only: Browse, BrowseNext (servers that split long reference lists are
  followed) and Read, batched (1,000 nodes per call). Nothing is written to
  the server and nothing is subscribed. The export signs in on its own
  session with the connection's security policy, mode and user.
- Limits: levels below the root (default 16, at most 64) and nodes (default
  50,000, at most 1,000,000). When the node limit stops the walk the file
  says `truncated`.
- Each node is listed once, under the first parent it was found at (a
  breadth-first walk, so the shortest path).
- In the app the export shows its progress and can be stopped; a stopped
  export writes no file. The file is written beside its final name first and
  renamed when whole.
- It is part of the OPC UA client, which is in Community: the export in the
  app and `voltrus opcua inventory` work without Pro.

### Columns (CSV) and fields (JSON `nodes`)

| Column | Example |
| --- | --- |
| `node_id` | `ns=2;s=Plant.Line1.Temp` |
| `node_id_nsu` | `nsu=urn:voltrus:plant;s=Plant.Line1.Temp` (namespace 0 ids as they are) |
| `browse_path` | `/2:Plant/2:Line1/2:Temp` |
| `browse_path_nsu` | `/{urn:voltrus:plant}Plant/{urn:voltrus:plant}Line1/{urn:voltrus:plant}Temp` |
| `browse_name` | `2:Temp` |
| `display_name` | `Temp` |
| `node_class` | `Object`, `Variable`, `Method`, ... |
| `data_type` | Variables: `Double`, or the browse name of a server-defined type |
| `reference_type` | The reference from the parent: `Organizes`, `HasComponent`, `HasProperty` |
| `access_level` | Variables: the AccessLevel bits (`3`) |
| `access` | Variables: the bits in words (`CurrentRead|CurrentWrite`) |
| `namespace_uri` | `urn:voltrus:plant` |
| `parent_node_id` | The node it was found under (the root for the first level) |
| `depth` | 1 for the root's children |

The CSV is RFC 4180 (quoted fields where needed, CRLF line ends) with a
header line. The JSON is one object:

```json
{
  "format": "voltrus-opcua-inventory",
  "version": 1,
  "endpoint": "opc.tcp://10.0.0.5:4840",
  "exported_at": "2026-12-10T08:00:00.000Z",
  "root": "i=85",
  "root_path": "",
  "namespaces": ["http://opcfoundation.org/UA/", "urn:server", "urn:voltrus:plant"],
  "max_depth": 16,
  "max_nodes": 50000,
  "truncated": false,
  "nodes": [ { "node_id": "ns=2;s=Plant", "...": "..." } ]
}
```

With `--root` (or "Export inventory from here…") the browse paths still
start at the Objects folder: the root's own path is found by walking up its
parents and is kept in `root_path`.

## Offline viewer

⌘K "Open OPC UA inventory…" opens a CSV or JSON inventory with no server:
the tree as the file lists it (objects, then variables, then methods, by
name), each node's details, and the same copy actions (buttons and
right-click). Carry the file out of the plant and study it on a laptop.

## Code

- `crates/mt-opcua/src/address.rs`: parsing and printing the forms.
- `crates/mt-opcua/src/inventory.rs`: the file model, CSV and JSON.
- `crates/mt-opcua/src/opcua_client/inventory.rs`: resolving addresses,
  a node's addresses, the walk.
- `vt-engine/src/opcua/inventory.rs`: the export session and the engine
  command; `vt-engine/src/opcua/client.rs` resolves addresses at connect.
- `vt-app/src/model/opcua_inventory.rs`, `views/opcua_inventory.rs`: the
  sheets and the node menu.
- Tests: `vt-engine/tests/opcua_inventory.rs` (two plant servers with
  different namespace orders, a reconnect to a reordered server, the files,
  limits, cancel), `vt-cli/tests/cli.rs` (the command in any licence).
