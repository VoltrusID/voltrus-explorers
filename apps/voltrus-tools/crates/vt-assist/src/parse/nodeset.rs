//! OPC UA NodeSet2 XML: an OPC UA client monitoring the file's variables.
//!
//! Only instance variables become points. Type definitions (object, variable
//! and data types) and the variables declared inside them (the ones with a
//! modelling rule) describe what instances look like and are counted in the
//! notes; so are properties, which hold fixed facts rather than values to
//! watch. Node ids keep the file's namespace numbers: a server may number
//! its namespaces differently, so points outside namespace 0 are medium
//! confidence and the notes name each namespace.

use std::collections::HashMap;

use vt_protocol::{OpcuaClientSpec, Protocol, SessionSpec};

use super::xml::{self, Element};
use super::{clip, count};
use crate::proposal::{
    Change, Citation, Confidence, Group, Item, ItemId, Locator, PointDraft, Proposal, Target,
};

const TYPE_NODES: [&str; 4] = [
    "UAObjectType",
    "UAVariableType",
    "UADataType",
    "UAReferenceType",
];
/// `PropertyType`.
const PROPERTY_TYPE: &str = "i=68";
/// Hierarchical references a child points back to its parent with, by name
/// and by node id.
const HIERARCHICAL: [(&str, &str); 5] = [
    ("HasComponent", "i=47"),
    ("HasProperty", "i=46"),
    ("Organizes", "i=35"),
    ("HasOrderedComponent", "i=49"),
    ("HasAddIn", "i=17604"),
];
const HAS_MODELLING_RULE: (&str, &str) = ("HasModellingRule", "i=37");
const HAS_TYPE_DEFINITION: (&str, &str) = ("HasTypeDefinition", "i=40");

fn builtin(id: &str) -> Option<&'static str> {
    Some(match id {
        "i=1" => "Boolean",
        "i=2" => "SByte",
        "i=3" => "Byte",
        "i=4" => "Int16",
        "i=5" => "UInt16",
        "i=6" => "Int32",
        "i=7" => "UInt32",
        "i=8" => "Int64",
        "i=9" => "UInt64",
        "i=10" => "Float",
        "i=11" => "Double",
        "i=12" => "String",
        "i=13" => "DateTime",
        "i=15" => "ByteString",
        "i=21" => "LocalizedText",
        "i=26" => "Number",
        "i=27" => "Integer",
        "i=28" => "UInteger",
        _ => return None,
    })
}

struct Node<'a> {
    element: &'a Element,
    name: String,
    parent: Option<String>,
}

fn references(element: &Element) -> impl Iterator<Item = &Element> {
    element
        .child("References")
        .into_iter()
        .flat_map(|refs| refs.children_named("Reference"))
}

fn is_inverse(reference: &Element) -> bool {
    reference
        .attr("IsForward")
        .is_some_and(|forward| forward.eq_ignore_ascii_case("false"))
}

pub fn read(text: &str, stem: &str, proposal: &mut Proposal) -> Result<(), String> {
    let root = xml::parse(text)?;
    let namespaces: Vec<String> = root
        .child("NamespaceUris")
        .map(|uris| {
            uris.children_named("Uri")
                .map(|uri| uri.text.trim().to_owned())
                .collect()
        })
        .unwrap_or_default();
    let aliases: HashMap<&str, &str> = root
        .child("Aliases")
        .map(|aliases| {
            aliases
                .children_named("Alias")
                .filter_map(|alias| Some((alias.attr("Alias")?, alias.text.trim())))
                .collect()
        })
        .unwrap_or_default();
    let resolve = |id: &str| -> String { aliases.get(id).map_or(id, |target| target).to_owned() };
    // A reference type written as its name, an alias or its node id.
    let is_kind = |kind: Option<&str>, (name, id): (&str, &str)| {
        kind.is_some_and(|kind| kind == name || resolve(kind) == id)
    };

    let mut nodes: HashMap<String, Node<'_>> = HashMap::new();
    for element in &root.children {
        let Some(id) = element.attr("NodeId") else {
            continue;
        };
        let name = element
            .child("DisplayName")
            .map(|name| name.text.trim().to_owned())
            .filter(|name| !name.is_empty())
            .or_else(|| {
                element
                    .attr("BrowseName")
                    .map(|name| name.rsplit_once(':').map_or(name, |(_, n)| n).to_owned())
            })
            .unwrap_or_else(|| id.to_owned());
        let parent = element.attr("ParentNodeId").map(&resolve).or_else(|| {
            references(element)
                .find(|reference| {
                    is_inverse(reference)
                        && HIERARCHICAL
                            .iter()
                            .any(|&kind| is_kind(reference.attr("ReferenceType"), kind))
                })
                .map(|reference| resolve(reference.text.trim()))
        });
        nodes.insert(
            resolve(id),
            Node {
                element,
                name,
                parent,
            },
        );
    }

    // Inside a type definition, however deep.
    let in_type = |mut id: Option<String>| {
        for _ in 0..64 {
            let Some(current) = id else { return false };
            let Some(node) = nodes.get(&current) else {
                return false;
            };
            if TYPE_NODES.contains(&node.element.name.as_str()) {
                return true;
            }
            id = node.parent.clone();
        }
        false
    };
    let path = |id: &str| {
        let mut names = Vec::new();
        let mut current = Some(id.to_owned());
        while let Some(key) = current {
            let Some(node) = nodes.get(&key) else { break };
            names.push(node.name.clone());
            // Stop at the standard folders (Objects, Server) of namespace 0.
            current = node
                .parent
                .clone()
                .filter(|parent| !parent.starts_with("i="));
            if names.len() > 12 {
                break;
            }
        }
        names.reverse();
        names.join(".")
    };

    let connection = ItemId(0);
    let mut items = vec![Item::new(
        connection,
        Change::NewConnection {
            name: stem.to_owned(),
            spec: SessionSpec::OpcuaClient(OpcuaClientSpec {
                endpoint: String::new(),
                ..OpcuaClientSpec::default()
            }),
            document_host: None,
        },
        Confidence::High,
    )];
    let (mut declarations, mut properties, mut types) = (0, 0, 0);
    let mut variables: Vec<&Element> = Vec::new();
    for element in &root.children {
        match element.name.as_str() {
            name if TYPE_NODES.contains(&name) => types += 1,
            "UAVariable" => variables.push(element),
            _ => {}
        }
    }
    let mut namespaced = false;
    for element in variables {
        let Some(raw_id) = element.attr("NodeId") else {
            continue;
        };
        let id = resolve(raw_id);
        let node = &nodes[&id];
        let declared = references(element)
            .any(|reference| is_kind(reference.attr("ReferenceType"), HAS_MODELLING_RULE));
        if declared || in_type(node.parent.clone()) {
            declarations += 1;
            continue;
        }
        let property = references(element).any(|reference| {
            is_kind(reference.attr("ReferenceType"), HAS_TYPE_DEFINITION)
                && resolve(reference.text.trim()) == PROPERTY_TYPE
        });
        if property {
            properties += 1;
            continue;
        }
        let data_type = element.attr("DataType").map(|data_type| {
            let target = resolve(data_type);
            match builtin(&target) {
                Some(name) => name.to_owned(),
                None if aliases.contains_key(data_type) => data_type.to_owned(),
                None => nodes.get(&target).map_or(target, |node| node.name.clone()),
            }
        });
        let confidence = if id.starts_with("ns=") {
            namespaced = true;
            Confidence::Medium
        } else {
            Confidence::High
        };
        let item_id = ItemId(u32::try_from(items.len()).unwrap_or(u32::MAX));
        items.push(
            Item::new(
                item_id,
                Change::Point {
                    target: Target::New { item: connection },
                    point: PointDraft::Opcua {
                        node_id: id.clone(),
                        name: path(&id),
                        data_type,
                    },
                },
                confidence,
            )
            .cite(Citation {
                doc: 0,
                at: Locator::Node {
                    node_id: id.clone(),
                },
                quote: clip(element.attr("BrowseName").unwrap_or(&node.name), 120),
            }),
        );
    }
    if namespaced {
        let list: Vec<String> = namespaces
            .iter()
            .enumerate()
            .map(|(index, uri)| format!("ns={} is {uri}", index + 1))
            .collect();
        proposal.notes.push(format!(
            "Node ids use the file's namespace numbers ({}). Check them against the server's namespace array",
            list.join(", ")
        ));
    }
    if declarations + properties + types > 0 {
        proposal.notes.push(format!(
            "Not proposed: {}, {} and {}",
            count(types, "type definition"),
            count(declarations, "type member"),
            count(properties, "property")
        ));
    }
    let title = root
        .child("Models")
        .and_then(|models| models.child("Model"))
        .and_then(|model| model.attr("ModelUri"))
        .map_or_else(|| stem.to_owned(), str::to_owned);
    proposal.groups.push(Group {
        title,
        protocol: Some(Protocol::Opcua),
        items,
    });
    Ok(())
}
