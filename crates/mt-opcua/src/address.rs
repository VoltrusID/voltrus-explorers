//! Node addresses that survive a server's namespace order: `nsu=<uri>;<id>` node ids and browse
//! paths from the Objects folder.
//!
//! A server numbers its namespaces in its NamespaceArray, and the number of a namespace can change
//! from one server (or one start-up) to the next, so `ns=3;s=Temp` can point at another node
//! tomorrow. These forms name the namespace by its URI, or the node by its place in the tree, and
//! are turned into the server's current `ns=` id when a session connects
//! ([`crate::OpcUaProtocolClient::resolve_addresses`]).
//!
//! ## Forms
//!
//! * `ns=2;s=Plant.Temp`, `i=2258`: a node id, used as it is.
//! * `nsu=urn:voltrus:plant;s=Plant.Temp`: the namespace by URI (OPC UA Part 6, 5.3.1.11). The URI
//!   ends at the first `;` followed by `i=`, `s=`, `g=` or `b=`.
//! * A browse path, starting with `/`, from the Objects folder: one segment per hierarchical
//!   reference, each a browse name.
//!   - `/2:Plant/2:Reactor/2:Temperature`: namespace by index (the standard relative-path text);
//!     this form shows what the server numbers the namespace now and changes with it.
//!   - `/{urn:voltrus:plant}Plant/{urn:voltrus:plant}Reactor/{urn:voltrus:plant}Temperature`: the
//!     namespace by URI, in braces; this form survives a new namespace order.
//!   - `/Server/ServerStatus`: no prefix is namespace 0 (the OPC UA namespace).
//!   - In a name, `&` escapes the next character: `&/` is a `/` in the name, `&&` an `&`, `&{` a
//!     `{` and `&:` a `:`.

/// A namespace as a browse-path segment names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Namespace {
    Index(u16),
    Uri(String),
}

/// One browse name of a browse path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathSegment {
    pub namespace: Namespace,
    pub name: String,
}

/// An address as the user typed or saved it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeAddress {
    /// A plain node id (`ns=2;s=…`, `i=…`), or `Objects` / `Root`.
    Id(String),
    /// `nsu=<uri>;<identifier>`.
    Nsu { uri: String, identifier: String },
    /// A browse path from the Objects folder.
    Path(Vec<PathSegment>),
}

/// The OPC UA namespace, always index 0.
pub const UA_NAMESPACE: &str = "http://opcfoundation.org/UA/";

/// Whether `text` is an address that needs the server to become a node id (`nsu=` or a browse
/// path), as opposed to a node id used as typed.
pub fn is_portable(text: &str) -> bool {
    let text = text.trim();
    text.starts_with("nsu=") || text.starts_with('/')
}

fn identifier_start(text: &str) -> Option<usize> {
    // The URI ends at the first `;i=`, `;s=`, `;g=` or `;b=`.
    let bytes = text.as_bytes();
    (0..bytes.len().saturating_sub(2)).find(|&i| {
        bytes[i] == b';'
            && matches!(bytes[i + 1], b'i' | b's' | b'g' | b'b')
            && bytes[i + 2] == b'='
    })
}

/// Parse an address. Plain node ids are not checked here (the session parses them).
pub fn parse(text: &str) -> Result<NodeAddress, String> {
    let text = text.trim();
    if let Some(rest) = text.strip_prefix("nsu=") {
        let at = identifier_start(rest).ok_or_else(|| {
            format!("“{text}” is not an nsu= node id (e.g. nsu=urn:example:plant;s=Line1.Temp)")
        })?;
        let uri = rest[..at].replace("%3B", ";").replace("%3b", ";");
        if uri.is_empty() {
            return Err(format!("“{text}” has no namespace URI after nsu="));
        }
        return Ok(NodeAddress::Nsu {
            uri,
            identifier: rest[at + 1..].to_owned(),
        });
    }
    if text.starts_with('/') {
        return parse_path(text).map(NodeAddress::Path);
    }
    Ok(NodeAddress::Id(text.to_owned()))
}

/// Split a browse path into its segments' raw text: `/` separates, except inside `{…}` or after
/// the escape `&`.
fn split_path(text: &str) -> Result<Vec<String>, String> {
    let mut segments = Vec::new();
    let mut current = String::new();
    let mut chars = text.chars().peekable();
    let mut braces = false;
    // The leading `/`.
    chars.next();
    while let Some(c) = chars.next() {
        match c {
            '&' if !braces => {
                current.push('&');
                match chars.next() {
                    Some(next) => current.push(next),
                    None => return Err(format!("“{text}” ends with the escape &")),
                }
            }
            '{' if current.is_empty() && !braces => {
                braces = true;
                current.push(c);
            }
            '}' if braces => {
                braces = false;
                current.push(c);
            }
            '/' if !braces => segments.push(std::mem::take(&mut current)),
            _ => current.push(c),
        }
    }
    if braces {
        return Err(format!("“{text}” has a {{ without its }}"));
    }
    segments.push(current);
    Ok(segments)
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '&' {
            if let Some(next) = chars.next() {
                out.push(next);
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn parse_path(text: &str) -> Result<Vec<PathSegment>, String> {
    let raw = split_path(text)?;
    if raw.len() == 1 && raw[0].is_empty() {
        return Err(
            "“/” is the Objects folder itself; add the browse names below it (e.g. /2:Plant)"
                .into(),
        );
    }
    raw.into_iter()
        .map(|segment| {
            if segment.is_empty() {
                return Err(format!("“{text}” has an empty segment (//)"));
            }
            if let Some(rest) = segment.strip_prefix('{') {
                let (uri, name) = rest
                    .split_once('}')
                    .ok_or_else(|| format!("“{segment}” has no closing }}"))?;
                if uri.is_empty() {
                    return Err(format!("“{segment}” has an empty namespace URI"));
                }
                return Ok(PathSegment {
                    namespace: Namespace::Uri(uri.to_owned()),
                    name: unescape(name),
                });
            }
            // `<digits>:name`; an escaped `&:` is part of the name.
            let digits = segment.bytes().take_while(u8::is_ascii_digit).count();
            if digits > 0 && segment.as_bytes().get(digits) == Some(&b':') {
                let index = segment[..digits].parse::<u16>().map_err(|_| {
                    format!(
                        "“{segment}”: {} is not a namespace index",
                        &segment[..digits]
                    )
                })?;
                return Ok(PathSegment {
                    namespace: Namespace::Index(index),
                    name: unescape(&segment[digits + 1..]),
                });
            }
            Ok(PathSegment {
                namespace: Namespace::Index(0),
                name: unescape(&segment),
            })
        })
        .collect()
}

fn escape(name: &str, namespace_zero: bool) -> String {
    let mut out = String::with_capacity(name.len());
    for (i, c) in name.chars().enumerate() {
        let reserved =
            matches!(c, '/' | '&') || (c == '{' && i == 0) || (c == ':' && namespace_zero);
        if reserved {
            out.push('&');
        }
        out.push(c);
    }
    out
}

/// A browse path's text with each namespace by index: `/2:Plant/2:Temp`.
pub fn path_by_index(segments: &[(u16, String)]) -> String {
    let mut out = String::new();
    for (index, name) in segments {
        out.push('/');
        if *index == 0 {
            out.push_str(&escape(name, true));
        } else {
            out.push_str(&format!("{index}:{}", escape(name, false)));
        }
    }
    out
}

/// A browse path's text with each namespace by URI: `/{urn:x}Plant/{urn:x}Temp` (namespace 0
/// without a prefix). An index with no URI in `namespaces` stays an index.
pub fn path_by_uri(segments: &[(u16, String)], namespaces: &[String]) -> String {
    let mut out = String::new();
    for (index, name) in segments {
        out.push('/');
        match (index, namespaces.get(usize::from(*index))) {
            (0, _) => out.push_str(&escape(name, true)),
            (_, Some(uri)) if !uri.is_empty() && !uri.contains('}') => {
                out.push_str(&format!("{{{uri}}}{}", escape(name, false)));
            }
            _ => out.push_str(&format!("{index}:{}", escape(name, false))),
        }
    }
    out
}

/// The `nsu=` form of a node id printed as the server prints it (`ns=2;s=Temp`), given the
/// server's NamespaceArray. Namespace 0 ids stay as they are (`i=2258`); an index the array lacks
/// keeps its `ns=` form.
pub fn nsu_form(node_id: &str, namespaces: &[String]) -> String {
    let Some(rest) = node_id.strip_prefix("ns=") else {
        return node_id.to_owned();
    };
    let Some((index, identifier)) = rest.split_once(';') else {
        return node_id.to_owned();
    };
    match index
        .parse::<usize>()
        .ok()
        .and_then(|index| namespaces.get(index))
    {
        Some(uri) if !uri.is_empty() => format!("nsu={};{identifier}", uri.replace(';', "%3B")),
        _ => node_id.to_owned(),
    }
}

/// The namespace index of a node id as the server prints it (0 without `ns=`).
pub fn namespace_index(node_id: &str) -> u16 {
    node_id
        .strip_prefix("ns=")
        .and_then(|rest| rest.split_once(';'))
        .and_then(|(index, _)| index.parse().ok())
        .unwrap_or(0)
}

/// The index of `uri` in a NamespaceArray, or an error naming what the server has.
pub fn index_of(uri: &str, namespaces: &[String]) -> Result<u16, String> {
    if uri == UA_NAMESPACE {
        return Ok(0);
    }
    namespaces
        .iter()
        .position(|known| known == uri)
        .and_then(|index| u16::try_from(index).ok())
        .ok_or_else(|| {
            format!(
                "The server has no namespace “{uri}” (it has: {})",
                namespaces
                    .iter()
                    .enumerate()
                    .map(|(index, uri)| format!("{index} {uri}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spaces() -> Vec<String> {
        vec![
            UA_NAMESPACE.into(),
            "urn:server".into(),
            "urn:voltrus:plant".into(),
        ]
    }

    #[test]
    fn nsu_ids_split_at_the_identifier() {
        assert_eq!(
            parse("nsu=urn:voltrus:plant;s=Plant.Reactor.Temperature").unwrap(),
            NodeAddress::Nsu {
                uri: "urn:voltrus:plant".into(),
                identifier: "s=Plant.Reactor.Temperature".into()
            }
        );
        // A URI with ; in it, escaped, and an http URI.
        assert_eq!(
            parse("nsu=http://x.org/a%3Bb;i=12").unwrap(),
            NodeAddress::Nsu {
                uri: "http://x.org/a;b".into(),
                identifier: "i=12".into()
            }
        );
        assert!(parse("nsu=urn:x").is_err());
        assert!(parse("nsu=;s=A").is_err());
        assert_eq!(
            parse("ns=2;s=A").unwrap(),
            NodeAddress::Id("ns=2;s=A".into())
        );
    }

    #[test]
    fn browse_paths_take_indexes_uris_and_escapes() {
        let path = parse("/2:Plant/{http://x.org/UA/}Line&/1/Server/0:Temp").unwrap();
        assert_eq!(
            path,
            NodeAddress::Path(vec![
                PathSegment {
                    namespace: Namespace::Index(2),
                    name: "Plant".into()
                },
                PathSegment {
                    namespace: Namespace::Uri("http://x.org/UA/".into()),
                    name: "Line/1".into()
                },
                PathSegment {
                    namespace: Namespace::Index(0),
                    name: "Server".into()
                },
                PathSegment {
                    namespace: Namespace::Index(0),
                    name: "Temp".into()
                },
            ])
        );
        assert!(parse("/").is_err());
        assert!(parse("/2:A//2:B").is_err());
        assert!(parse("/{urn:x").is_err());
        assert!(parse("/A&").is_err());
    }

    #[test]
    fn paths_print_and_parse_back() {
        let segments = vec![
            (2u16, "Plant".to_string()),
            (2, "A/B & C".into()),
            (0, "1:odd".into()),
        ];
        let by_index = path_by_index(&segments);
        assert_eq!(by_index, "/2:Plant/2:A&/B && C/1&:odd");
        let by_uri = path_by_uri(&segments, &spaces());
        assert_eq!(
            by_uri,
            "/{urn:voltrus:plant}Plant/{urn:voltrus:plant}A&/B && C/1&:odd"
        );
        for text in [by_index, by_uri] {
            let NodeAddress::Path(parsed) = parse(&text).unwrap() else {
                panic!("{text}")
            };
            let names: Vec<&str> = parsed.iter().map(|s| s.name.as_str()).collect();
            assert_eq!(names, ["Plant", "A/B & C", "1:odd"], "{text}");
        }
    }

    #[test]
    fn nsu_forms_and_indexes() {
        assert_eq!(
            nsu_form("ns=2;s=Plant.Temp", &spaces()),
            "nsu=urn:voltrus:plant;s=Plant.Temp"
        );
        assert_eq!(nsu_form("i=2258", &spaces()), "i=2258");
        assert_eq!(nsu_form("ns=9;i=1", &spaces()), "ns=9;i=1");
        assert_eq!(namespace_index("ns=2;s=A"), 2);
        assert_eq!(namespace_index("i=85"), 0);
        assert_eq!(index_of("urn:voltrus:plant", &spaces()), Ok(2));
        let missing = index_of("urn:nope", &spaces()).unwrap_err();
        assert!(
            missing.contains("urn:nope") && missing.contains("2 urn:voltrus:plant"),
            "{missing}"
        );
        assert!(is_portable("nsu=urn:x;i=1") && is_portable(" /2:A") && !is_portable("ns=2;i=1"));
    }
}
