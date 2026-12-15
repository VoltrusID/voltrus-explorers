//! A small XML reader for drawing files (`.qet`, AutomationML, Siemens tag tables): elements,
//! attributes, text, CDATA, comments, processing instructions and a DOCTYPE without an internal
//! subset; the five predefined entities and numeric references. Names are kept as written (no
//! namespaces). The same rules as Voltrus Commissioning's reader, so both read a file alike.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;

#[derive(Debug, Clone, Default)]
pub struct Node {
    pub name: String,
    pub attrs: HashMap<String, String>,
    pub children: Vec<Node>,
    pub text: String,
}

impl Node {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.get(name).map(String::as_str)
    }

    pub fn child(&self, name: &str) -> Option<&Node> {
        self.children.iter().find(|c| c.name == name)
    }

    pub fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Node> + 'a {
        self.children.iter().filter(move |c| c.name == name)
    }

    /// Every descendant with this name, depth first.
    pub fn descendants<'a>(&'a self, name: &str, out: &mut Vec<&'a Node>) {
        for c in &self.children {
            if c.name == name {
                out.push(c);
            }
            c.descendants(name, out);
        }
    }

    pub fn all(&self, name: &str) -> Vec<&Node> {
        let mut out = Vec::new();
        self.descendants(name, &mut out);
        out
    }
}

/// The trimmed text of a node, or "" for none.
pub fn text_of(node: Option<&Node>) -> String {
    node.map(|n| n.text.trim().to_owned()).unwrap_or_default()
}

pub fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_owned();
    }
    static ENTITY: LazyLock<Regex> = LazyLock::new(|| {
        #[allow(clippy::expect_used)]
        Regex::new(r"(?i)&(#x[0-9a-f]+|#[0-9]+|[a-z]+);").expect("a valid pattern")
    });
    ENTITY
        .replace_all(s, |caps: &regex::Captures<'_>| {
            let whole = caps[0].to_owned();
            let e = &caps[1];
            if let Some(num) = e.strip_prefix('#') {
                let n = match num.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16).ok(),
                    None => num.parse::<u32>().ok(),
                };
                return n
                    .filter(|&n| n > 0)
                    .and_then(char::from_u32)
                    .map_or(whole, String::from);
            }
            match e {
                "amp" => "&".to_owned(),
                "lt" => "<".to_owned(),
                "gt" => ">".to_owned(),
                "quot" => "\"".to_owned(),
                "apos" => "'".to_owned(),
                _ => whole,
            }
        })
        .into_owned()
}

/// Parses a document and returns its root element.
pub fn parse(src: &str) -> Result<Node, String> {
    static ATTR: LazyLock<Regex> = LazyLock::new(|| {
        #[allow(clippy::expect_used)]
        Regex::new(r#"([^\s=/>]+)\s*=\s*("([^"]*)"|'([^']*)')"#).expect("a valid pattern")
    });
    let mut stack: Vec<Node> = vec![Node {
        name: "#document".into(),
        ..Node::default()
    }];
    let bytes = src.as_bytes();
    let n = src.len();
    let mut i = 0;
    let find = |from: usize, pat: &str| src[from..].find(pat).map(|p| p + from);
    while i < n {
        let Some(lt) = find(i, "<") else {
            if let Some(top) = stack.last_mut() {
                top.text.push_str(&decode_entities(&src[i..]));
            }
            break;
        };
        if lt > i
            && let Some(top) = stack.last_mut()
        {
            top.text.push_str(&decode_entities(&src[i..lt]));
        }
        let rest = &src[lt..];
        if rest.starts_with("<!--") {
            let end = find(lt + 4, "-->").ok_or("Unclosed comment")?;
            i = end + 3;
        } else if rest.starts_with("<![CDATA[") {
            let end = find(lt + 9, "]]>").ok_or("Unclosed CDATA")?;
            if let Some(top) = stack.last_mut() {
                top.text.push_str(&src[lt + 9..end]);
            }
            i = end + 3;
        } else if rest.starts_with("<?") {
            let end = find(lt + 2, "?>").ok_or("Unclosed processing instruction")?;
            i = end + 2;
        } else if rest.starts_with("<!") {
            let end = find(lt + 2, ">").ok_or("Unclosed declaration")?;
            i = end + 1;
        } else if bytes.get(lt + 1) == Some(&b'/') {
            let end = find(lt, ">").ok_or("Unclosed end tag")?;
            let name = src[lt + 2..end].trim();
            if stack.len() < 2 || stack.last().is_none_or(|open| open.name != name) {
                return Err(format!("Unexpected </{name}>"));
            }
            if let Some(open) = stack.pop()
                && let Some(parent) = stack.last_mut()
            {
                parent.children.push(open);
            }
            i = end + 1;
        } else {
            // A start tag: the closing '>' outside quotes.
            let mut j = lt + 1;
            let mut quote: Option<u8> = None;
            while j < n {
                let c = bytes[j];
                match quote {
                    Some(q) if c == q => quote = None,
                    Some(_) => {}
                    None if c == b'"' || c == b'\'' => quote = Some(c),
                    None if c == b'>' => break,
                    None => {}
                }
                j += 1;
            }
            if j >= n {
                return Err("Unclosed start tag".into());
            }
            let mut body = &src[lt + 1..j];
            let self_close = body.ends_with('/');
            if self_close {
                body = &body[..body.len() - 1];
            }
            let name_end = body
                .find(|c: char| c.is_whitespace() || c == '/' || c == '>')
                .unwrap_or(body.len());
            if name_end == 0 {
                return Err("Tag without a name".into());
            }
            let mut node = Node {
                name: body[..name_end].to_owned(),
                ..Node::default()
            };
            for caps in ATTR.captures_iter(&body[name_end..]) {
                let value = caps
                    .get(3)
                    .or_else(|| caps.get(4))
                    .map_or("", |m| m.as_str());
                node.attrs
                    .insert(caps[1].to_owned(), decode_entities(value));
            }
            if self_close {
                if let Some(top) = stack.last_mut() {
                    top.children.push(node);
                }
            } else {
                stack.push(node);
            }
            i = j + 1;
        }
    }
    if stack.len() != 1 {
        let open = stack.last().map(|n| n.name.clone()).unwrap_or_default();
        return Err(format!("Unclosed <{open}>"));
    }
    stack
        .pop()
        .and_then(|doc| doc.children.into_iter().next())
        .ok_or_else(|| "No root element".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_entities_cdata_comments_and_quotes() {
        let n = parse(
            "<?xml version=\"1.0\"?><!-- c --><a x='1 &amp; 2' y=\"&#x41;\"><b>t&lt;1</b><![CDATA[<raw>]]></a>",
        )
        .expect("valid");
        assert_eq!(n.attr("x"), Some("1 & 2"));
        assert_eq!(n.attr("y"), Some("A"));
        assert_eq!(n.children[0].text, "t<1");
        assert_eq!(n.text, "<raw>");
        assert!(parse("<project><diagram>").is_err());
        assert!(parse("<a></b>").is_err());
    }
}
