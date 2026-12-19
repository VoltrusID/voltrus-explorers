//! Turning `nsu=` ids and browse paths into the server's node ids, the addresses of a node, and
//! the address-space inventory walk. All of it Browse, BrowseNext, Read and
//! TranslateBrowsePathsToNodeIds: nothing is written and nothing is subscribed.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};

use opcua::types::{
    AttributeId, BrowseDescription, BrowseDirection, BrowsePath, BrowseResultMask, NodeClass,
    NodeClassMask, NodeId, ObjectId, QualifiedName, ReadValueId, ReferenceTypeId, RelativePath,
    RelativePathElement, TimestampsToReturn, Variant,
};

use super::OpcUaProtocolClient;
use super::explore::{node, node_class_name, status_text, type_name};
use crate::address::{self, Namespace, NodeAddress};
use crate::inventory::{
    FORMAT, FORMAT_VERSION, Inventory, InventoryNode, InventoryOptions, InventoryProgress,
    MAX_DEPTH_LIMIT, MAX_NODES_LIMIT, access_words,
};
use crate::value_json::node_id_text;

/// Parents browsed per progress report (and cancel check).
const PARENTS_PER_STEP: usize = 250;
/// Highest number of levels walked up to find a root's path from the Objects folder.
const MAX_ROOT_PATH: usize = 32;

/// A node's addresses, for the copy actions.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NodeAddresses {
    pub node_id: String,
    pub node_id_nsu: String,
    /// Empty when the node is not under the Objects folder.
    pub browse_path: String,
    pub browse_path_nsu: String,
}

fn objects() -> NodeId {
    ObjectId::ObjectsFolder.into()
}

fn hierarchical(node_id: NodeId, direction: BrowseDirection) -> BrowseDescription {
    BrowseDescription {
        node_id,
        browse_direction: direction,
        reference_type_id: ReferenceTypeId::HierarchicalReferences.into(),
        include_subtypes: true,
        node_class_mask: NodeClassMask::all().bits(),
        result_mask: BrowseResultMask::All as u32,
    }
}

fn browse_name_text(name: &QualifiedName) -> String {
    if name.namespace_index == 0 {
        name.name.as_ref().to_owned()
    } else {
        format!("{}:{}", name.namespace_index, name.name.as_ref())
    }
}

impl OpcUaProtocolClient {
    /// The server's NamespaceArray, by index.
    pub async fn namespace_uris(&self) -> Result<Vec<String>, String> {
        let found = self.read_namespaces().await?;
        let mut uris = vec![
            String::new();
            found
                .iter()
                .map(|ns| usize::from(ns.index) + 1)
                .max()
                .unwrap_or(1)
        ];
        for namespace in found {
            uris[usize::from(namespace.index)] = namespace.uri;
        }
        Ok(uris)
    }

    /// Turn addresses into the server's node ids as it numbers them now: node ids are used as they
    /// are, `nsu=` ids through the NamespaceArray, browse paths through
    /// TranslateBrowsePathsToNodeIds from the Objects folder. One result per address, in order:
    /// the node id (`ns=3;s=Temp`), or why the address does not name a node on this server.
    pub async fn resolve_addresses(
        &self,
        texts: &[String],
    ) -> Result<Vec<Result<String, String>>, String> {
        let parsed: Vec<Result<NodeAddress, String>> =
            texts.iter().map(|text| address::parse(text)).collect();
        let needs_namespaces = parsed.iter().any(|address| match address {
            Ok(NodeAddress::Nsu { .. }) => true,
            Ok(NodeAddress::Path(segments)) => segments
                .iter()
                .any(|segment| matches!(segment.namespace, Namespace::Uri(_))),
            _ => false,
        });
        let namespaces = if needs_namespaces {
            self.namespace_uris().await?
        } else {
            Vec::new()
        };

        let mut out: Vec<Result<String, String>> = Vec::with_capacity(texts.len());
        // Browse paths go in one TranslateBrowsePathsToNodeIds (per NODES_PER_CALL): their place in
        // `out` and the request.
        let mut paths: Vec<(usize, BrowsePath)> = Vec::new();
        for (index, (text, address)) in texts.iter().zip(parsed).enumerate() {
            let resolved = match address {
                Err(error) => Err(error),
                Ok(NodeAddress::Id(id)) => node(&id).map(|id| node_id_text(&id)),
                Ok(NodeAddress::Nsu { uri, identifier }) => address::index_of(&uri, &namespaces)
                    .and_then(|ns| {
                        let id = if ns == 0 {
                            identifier
                        } else {
                            format!("ns={ns};{identifier}")
                        };
                        node(&id)
                            .map(|id| node_id_text(&id))
                            .map_err(|_| format!("“{text}” is not an nsu= node id"))
                    }),
                Ok(NodeAddress::Path(segments)) => {
                    let elements: Result<Vec<RelativePathElement>, String> = segments
                        .iter()
                        .map(|segment| {
                            let ns = match &segment.namespace {
                                Namespace::Index(index) => *index,
                                Namespace::Uri(uri) => address::index_of(uri, &namespaces)?,
                            };
                            Ok(RelativePathElement {
                                reference_type_id: ReferenceTypeId::HierarchicalReferences.into(),
                                is_inverse: false,
                                include_subtypes: true,
                                target_name: QualifiedName::new(ns, segment.name.as_str()),
                            })
                        })
                        .collect();
                    match elements {
                        Ok(elements) => {
                            paths.push((
                                index,
                                BrowsePath {
                                    starting_node: objects(),
                                    relative_path: RelativePath {
                                        elements: Some(elements),
                                    },
                                },
                            ));
                            Err(String::new())
                        }
                        Err(error) => Err(error),
                    }
                }
            };
            out.push(resolved);
        }
        if !paths.is_empty() {
            let session = self.session()?;
            for chunk in paths.chunks(crate::ingest::NODES_PER_CALL) {
                let requests: Vec<BrowsePath> =
                    chunk.iter().map(|(_, path)| path.clone()).collect();
                let results = session
                    .translate_browse_paths_to_node_ids(&requests)
                    .await
                    .map_err(|e| format!("TranslateBrowsePathsToNodeIds failed: {e}"))?;
                for ((index, _), result) in chunk
                    .iter()
                    .zip(results.into_iter().map(Some).chain(std::iter::repeat(None)))
                {
                    let text = texts[*index].trim();
                    out[*index] = match result {
                        None => Err(format!("The server sent no result for “{text}”")),
                        Some(result) if result.status_code.is_bad() => Err(format!(
                            "The browse path “{text}” does not lead to a node on this server ({})",
                            status_text(result.status_code)
                        )),
                        Some(result) => result
                            .targets
                            .unwrap_or_default()
                            .into_iter()
                            .find(|target| target.remaining_path_index == u32::MAX && target.target_id.server_index == 0)
                            .map(|target| node_id_text(&target.target_id.node_id))
                            .ok_or_else(|| format!("The browse path “{text}” does not lead to a node on this server")),
                    };
                }
            }
        }
        Ok(out)
    }

    /// The browse names (namespace index, name) from the Objects folder down to `id`, walking up
    /// its hierarchical parents; `None` when the walk does not reach the Objects folder.
    async fn path_from_objects(&self, id: &NodeId) -> Result<Option<Vec<(u16, String)>>, String> {
        let session = self.session()?;
        let mut segments = Vec::new();
        let mut current = id.clone();
        for _ in 0..MAX_ROOT_PATH {
            if current == objects() {
                segments.reverse();
                return Ok(Some(segments));
            }
            let names = crate::ingest::read_chunked(
                session,
                &[ReadValueId {
                    node_id: current.clone(),
                    attribute_id: AttributeId::BrowseName as u32,
                    ..Default::default()
                }],
                TimestampsToReturn::Neither,
            )
            .await
            .map_err(|e| format!("Read failed: {e}"))?;
            match names.first().and_then(|value| value.value.as_ref()) {
                Some(Variant::QualifiedName(name)) => {
                    segments.push((name.namespace_index, name.name.as_ref().to_owned()));
                }
                _ => return Ok(None),
            }
            let parents = self
                .browse_all(vec![hierarchical(
                    current.clone(),
                    BrowseDirection::Inverse,
                )])
                .await?;
            let parent = parents
                .into_iter()
                .next()
                .and_then(|result| result.references)
                .unwrap_or_default()
                .into_iter()
                .find(|reference| {
                    reference.node_id.server_index == 0 && !reference.node_id.node_id.is_null()
                });
            match parent {
                Some(parent) => current = parent.node_id.node_id,
                None => return Ok(None),
            }
        }
        Ok(None)
    }

    /// A node's addresses: its id in both forms and its browse path from the Objects folder in
    /// both forms (empty when it is not under the Objects folder).
    pub async fn node_addresses(&self, node_id: &str) -> Result<NodeAddresses, String> {
        let id = node(node_id)?;
        let namespaces = self.namespace_uris().await?;
        let segments = self.path_from_objects(&id).await?.unwrap_or_default();
        let text = node_id_text(&id);
        Ok(NodeAddresses {
            node_id_nsu: address::nsu_form(&text, &namespaces),
            node_id: text,
            browse_path: if segments.is_empty() {
                String::new()
            } else {
                address::path_by_index(&segments)
            },
            browse_path_nsu: if segments.is_empty() {
                String::new()
            } else {
                address::path_by_uri(&segments, &namespaces)
            },
        })
    }

    /// Read the BrowseName of each id, as a name (namespace 0) or `ns:name`.
    async fn browse_names(&self, ids: &[NodeId]) -> HashMap<NodeId, String> {
        let mut names = HashMap::new();
        let Ok(session) = self.session() else {
            return names;
        };
        if ids.is_empty() {
            return names;
        }
        let reads: Vec<ReadValueId> = ids
            .iter()
            .map(|id| ReadValueId {
                node_id: id.clone(),
                attribute_id: AttributeId::BrowseName as u32,
                ..Default::default()
            })
            .collect();
        if let Ok(values) =
            crate::ingest::read_chunked(session, &reads, TimestampsToReturn::Neither).await
        {
            for (id, value) in ids.iter().zip(values) {
                if let Some(Variant::QualifiedName(name)) = value.value {
                    names.insert(id.clone(), name.name.as_ref().to_owned());
                }
            }
        }
        names
    }

    /// Walk the address space from `options.root` (the Objects folder unless given), level by
    /// level, following every hierarchical reference forward (continuation points followed), to
    /// at most `options.max_depth` levels and `options.max_nodes` nodes; then read every variable's
    /// DataType and AccessLevel, and the names of the data and reference types found, in batched
    /// reads. `progress` hears after every step; `cancel` stops the walk between steps
    /// (`Err("Cancelled")`). Each node is listed once, under the first parent it was found at.
    pub async fn inventory(
        &self,
        endpoint: &str,
        options: &InventoryOptions,
        progress: &mut (dyn FnMut(InventoryProgress) + Send),
        cancel: &AtomicBool,
    ) -> Result<Inventory, String> {
        let max_depth = options.max_depth.clamp(1, MAX_DEPTH_LIMIT);
        let max_nodes = options.max_nodes.clamp(1, MAX_NODES_LIMIT);
        let session = self.session()?.clone();
        let namespaces = self.namespace_uris().await?;
        let cancelled = || cancel.load(Ordering::Relaxed);

        // The root and its browse path from the Objects folder.
        let root_text = options.root.trim();
        let root = if root_text.is_empty() || root_text.eq_ignore_ascii_case("objects") {
            objects()
        } else {
            let resolved = self.resolve_addresses(&[root_text.to_owned()]).await?;
            let id = resolved
                .into_iter()
                .next()
                .unwrap_or_else(|| Err("No root".into()))?;
            node(&id)?
        };
        let root_segments = self.path_from_objects(&root).await?;

        struct Found {
            id: NodeId,
            browse_name: QualifiedName,
            display_name: String,
            class: NodeClass,
            reference_type: NodeId,
            parent: usize,
            depth: u32,
        }
        // Index usize::MAX: the root.
        let mut found: Vec<Found> = Vec::new();
        let mut seen: HashSet<NodeId> = HashSet::from([root.clone()]);
        let mut level: Vec<(usize, NodeId)> = vec![(usize::MAX, root.clone())];
        let mut truncated = false;
        let mut depth = 0;
        'walk: while depth < max_depth && !level.is_empty() {
            depth += 1;
            let mut next: Vec<(usize, NodeId)> = Vec::new();
            for step in level.chunks(PARENTS_PER_STEP) {
                if cancelled() {
                    return Err("Cancelled".into());
                }
                let descriptions = step
                    .iter()
                    .map(|(_, id)| hierarchical(id.clone(), BrowseDirection::Forward))
                    .collect();
                let results = self.browse_all(descriptions).await?;
                for ((parent, _), result) in step.iter().zip(results) {
                    if result.status_code.is_bad() {
                        continue;
                    }
                    for reference in result.references.unwrap_or_default() {
                        let target = reference.node_id;
                        if target.server_index != 0
                            || target.node_id.is_null()
                            || seen.contains(&target.node_id)
                        {
                            continue;
                        }
                        if found.len() >= max_nodes as usize {
                            truncated = true;
                            progress(InventoryProgress {
                                nodes: found.len() as u32,
                                depth,
                                queued: 0,
                            });
                            break 'walk;
                        }
                        seen.insert(target.node_id.clone());
                        next.push((found.len(), target.node_id.clone()));
                        found.push(Found {
                            id: target.node_id,
                            browse_name: reference.browse_name,
                            display_name: reference.display_name.text.as_ref().to_owned(),
                            class: reference.node_class,
                            reference_type: reference.reference_type_id,
                            parent: *parent,
                            depth,
                        });
                    }
                }
                progress(InventoryProgress {
                    nodes: u32::try_from(found.len()).unwrap_or(u32::MAX),
                    depth,
                    queued: u32::try_from(next.len()).unwrap_or(u32::MAX),
                });
            }
            level = next;
        }
        if cancelled() {
            return Err("Cancelled".into());
        }

        // Every variable's DataType and AccessLevel, two attributes per node, batched.
        let variables: Vec<usize> = (0..found.len())
            .filter(|&i| found[i].class == NodeClass::Variable)
            .collect();
        let reads: Vec<ReadValueId> = variables
            .iter()
            .flat_map(|&i| {
                [AttributeId::DataType, AttributeId::AccessLevel]
                    .into_iter()
                    .map(move |attribute| (i, attribute))
            })
            .map(|(i, attribute)| ReadValueId {
                node_id: found[i].id.clone(),
                attribute_id: attribute as u32,
                ..Default::default()
            })
            .collect();
        let values = if reads.is_empty() {
            Vec::new()
        } else {
            crate::ingest::read_chunked(&session, &reads, TimestampsToReturn::Neither)
                .await
                .map_err(|e| format!("Read failed: {e}"))?
        };
        let mut data_types: HashMap<usize, NodeId> = HashMap::new();
        let mut access: HashMap<usize, u8> = HashMap::new();
        for (n, &i) in variables.iter().enumerate() {
            match values.get(n * 2).and_then(|value| value.value.as_ref()) {
                Some(Variant::NodeId(id)) => {
                    data_types.insert(i, (**id).clone());
                }
                Some(Variant::ExpandedNodeId(id)) => {
                    data_types.insert(i, id.node_id.clone());
                }
                _ => {}
            }
            if let Some(Variant::Byte(level)) =
                values.get(n * 2 + 1).and_then(|value| value.value.as_ref())
            {
                access.insert(i, *level);
            }
        }
        if cancelled() {
            return Err("Cancelled".into());
        }

        // Names of the reference types and of the data types the built-in table does not know.
        let mut to_name: Vec<NodeId> = found.iter().map(|f| f.reference_type.clone()).collect();
        to_name.extend(
            data_types
                .values()
                .filter(|id| type_name(id) == node_id_text(id))
                .cloned(),
        );
        to_name.sort_by_key(node_id_text);
        to_name.dedup();
        let names = self.browse_names(&to_name).await;

        // Each node's browse path segments, from its parent's.
        let mut segments: Vec<Option<Vec<(u16, String)>>> = Vec::with_capacity(found.len());
        for f in &found {
            let parent = if f.parent == usize::MAX {
                root_segments.clone()
            } else {
                segments[f.parent].clone()
            };
            segments.push(parent.map(|mut path| {
                path.push((
                    f.browse_name.namespace_index,
                    f.browse_name.name.as_ref().to_owned(),
                ));
                path
            }));
        }
        let nodes = found
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let id = node_id_text(&f.id);
                let namespace = usize::from(f.id.namespace);
                let data_type = data_types
                    .get(&i)
                    .map(|id| {
                        let builtin = type_name(id);
                        if builtin == node_id_text(id) {
                            names.get(id).cloned().unwrap_or(builtin)
                        } else {
                            builtin
                        }
                    })
                    .unwrap_or_default();
                let path = segments[i].as_deref();
                InventoryNode {
                    node_id_nsu: address::nsu_form(&id, &namespaces),
                    node_id: id,
                    browse_path: path.map(address::path_by_index).unwrap_or_default(),
                    browse_path_nsu: path
                        .map(|path| address::path_by_uri(path, &namespaces))
                        .unwrap_or_default(),
                    browse_name: browse_name_text(&f.browse_name),
                    display_name: f.display_name.clone(),
                    node_class: node_class_name(f.class).to_owned(),
                    data_type,
                    reference_type: names
                        .get(&f.reference_type)
                        .cloned()
                        .unwrap_or_else(|| node_id_text(&f.reference_type)),
                    access_level: access.get(&i).copied(),
                    access: access
                        .get(&i)
                        .map(|level| access_words(*level))
                        .unwrap_or_default(),
                    namespace_uri: namespaces.get(namespace).cloned().unwrap_or_default(),
                    parent_node_id: if f.parent == usize::MAX {
                        node_id_text(&root)
                    } else {
                        node_id_text(&found[f.parent].id)
                    },
                    depth: f.depth,
                }
            })
            .collect();
        Ok(Inventory {
            format: FORMAT.into(),
            version: FORMAT_VERSION,
            endpoint: endpoint.to_owned(),
            exported_at: opcua::types::DateTime::now().to_rfc3339(),
            root: node_id_text(&root),
            root_path: root_segments
                .as_deref()
                .map(address::path_by_index)
                .unwrap_or_default(),
            namespaces,
            max_depth,
            max_nodes,
            truncated,
            nodes,
        })
    }
}
