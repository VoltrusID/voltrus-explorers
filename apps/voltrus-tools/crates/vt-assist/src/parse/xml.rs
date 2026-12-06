//! A small element tree over `quick-xml`, enough for NodeSet and GSDML:
//! local names (namespace prefixes dropped), attributes and text.

use quick_xml::events::Event;
use quick_xml::{Reader, escape::resolve_predefined_entity};

#[derive(Debug, Default)]
pub struct Element {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Element>,
    pub text: String,
}

impl Element {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    pub fn child(&self, name: &str) -> Option<&Element> {
        self.children.iter().find(|child| child.name == name)
    }

    pub fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Element> {
        self.children.iter().filter(move |child| child.name == name)
    }

    /// The first element named `name` at any depth, this one included.
    pub fn find(&self, name: &str) -> Option<&Element> {
        if self.name == name {
            return Some(self);
        }
        self.children.iter().find_map(|child| child.find(name))
    }

    /// Every element named `name` at any depth, in document order.
    pub fn find_all<'a>(&'a self, name: &str, out: &mut Vec<&'a Element>) {
        if self.name == name {
            out.push(self);
        }
        for child in &self.children {
            child.find_all(name, out);
        }
    }
}

fn local(name: &[u8]) -> String {
    let name = String::from_utf8_lossy(name);
    match name.rsplit_once(':') {
        Some((_, local)) => local.to_owned(),
        None => name.into_owned(),
    }
}

fn start(event: &quick_xml::events::BytesStart<'_>, reader: &Reader<&[u8]>) -> Element {
    let attrs = event
        .attributes()
        .flatten()
        .map(|attr| {
            let value = attr
                .decode_and_unescape_value(reader.decoder())
                .map(|value| value.into_owned())
                .unwrap_or_else(|_| String::from_utf8_lossy(&attr.value).into_owned());
            (local(attr.key.as_ref()), value)
        })
        .collect();
    Element {
        name: local(event.name().as_ref()),
        attrs,
        ..Element::default()
    }
}

/// The document's root element.
pub fn parse(text: &str) -> Result<Element, String> {
    let mut reader = Reader::from_str(text);
    let mut stack: Vec<Element> = Vec::new();
    let mut root = None;
    loop {
        let event = reader
            .read_event()
            .map_err(|error| format!("XML error at byte {}: {error}", reader.error_position()))?;
        match event {
            Event::Start(event) => stack.push(start(&event, &reader)),
            Event::Empty(event) => {
                let element = start(&event, &reader);
                match stack.last_mut() {
                    Some(parent) => parent.children.push(element),
                    None => root = Some(element),
                }
            }
            Event::End(_) => {
                let Some(element) = stack.pop() else {
                    return Err("XML error: an end tag without a start".into());
                };
                match stack.last_mut() {
                    Some(parent) => parent.children.push(element),
                    None => root = Some(element),
                }
            }
            Event::Text(text) => {
                if let Some(element) = stack.last_mut() {
                    element.text.push_str(&text.decode().unwrap_or_default());
                }
            }
            Event::CData(data) => {
                if let Some(element) = stack.last_mut() {
                    element
                        .text
                        .push_str(&String::from_utf8_lossy(&data.into_inner()));
                }
            }
            Event::GeneralRef(reference) => {
                if let Some(element) = stack.last_mut() {
                    if let Ok(Some(c)) = reference.resolve_char_ref() {
                        element.text.push(c);
                    } else {
                        let name = reference.decode().unwrap_or_default();
                        element
                            .text
                            .push_str(resolve_predefined_entity(&name).unwrap_or_default());
                    }
                }
            }
            Event::Eof => break,
            Event::Comment(_) | Event::Decl(_) | Event::PI(_) | Event::DocType(_) => {}
        }
    }
    root.ok_or_else(|| "XML error: no root element".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_a_tree() {
        let root = parse(
            "<?xml version=\"1.0\"?><a:Root xmlns:a=\"x\" a:k=\"1 &amp; 2\"><B>t &lt; u&#65;</B><B/><![CDATA[c]]></a:Root>",
        )
        .unwrap();
        assert_eq!(root.name, "Root");
        assert_eq!(root.attr("k"), Some("1 & 2"));
        assert_eq!(root.children_named("B").count(), 2);
        assert_eq!(root.child("B").unwrap().text, "t < uA");
        assert_eq!(root.text, "c");
        assert!(parse("<a><b></a>").is_err());
    }
}
