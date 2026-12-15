//! QElectroTech projects (`.qet`): for each PLC card, its pin texts (`I0.0`, `Q0.2`) and,
//! following the conductors through junctions and terminals, the first real device wired to
//! each pin. One point per wired I/O pin.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;

use crate::rules::{split_device_tag, type_from_address};
use crate::xml::{self, Node, text_of};
use crate::{Collector, DrawingFormat, DrawingResult, Fields};

fn re(pattern: &str) -> Regex {
    #[allow(clippy::expect_used)]
    Regex::new(pattern).expect("a valid pattern")
}

static PIN: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)^%?(?:[IEQA][XBWD]?\d+(?:\.\d+)?|P[IEQA]W\d+|AI\d+|AO\d+|DI\d+|DO\d+)$")
});
static POWER_PIN: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)^(\d*L[+-]|\d*M|N|PE|\d*V[+-]?|0V|24V|COM\d*|—|-|)$"));
static JUNCTION: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)114_connections|/connections?/|thruright|corner|junction|jonction"));
static TERMINAL: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)130_terminals|terminal|borne"));
static FOLIO_LINK: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)folio_referencing|coming_arrow|going_arrow"));
static PLC_TYPE: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)41_PLC_controllers|plc|sps|automate"));
static PLC_NAME: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\bPLC\b|\bSPS\b|automate"));
static OUT_TYPE: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)sort|output|ausg|\bdo\b|\bdq\b"));
static OUT_NAME: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)DO-|DQ|output|Ausg"));
static SCHEME: LazyLock<Regex> = LazyLock::new(|| re(r"^[^/]*://"));

/// A number as JavaScript's `Number()` reads an attribute: missing → NaN, blank → 0.
fn js_number(v: Option<&str>) -> f64 {
    match v {
        None => f64::NAN,
        Some(s) if s.trim().is_empty() => 0.0,
        Some(s) => s.trim().parse().unwrap_or(f64::NAN),
    }
}

fn sign(v: f64) -> f64 {
    if v > 0.0 {
        1.0
    } else if v < 0.0 {
        -1.0
    } else if v == 0.0 {
        0.0
    } else {
        f64::NAN
    }
}

struct Text {
    uuid: String,
    text: String,
    x: f64,
    y: f64,
}

struct Def {
    path: String,
    link_type: String,
    /// Terminal uuid and position (definition coordinates), in document order.
    terminals: Vec<(String, f64, f64)>,
    texts: Vec<Text>,
    names: Vec<String>,
}

fn definitions(root: &Node) -> Vec<Def> {
    let mut defs: Vec<Def> = Vec::new();
    fn walk(cat: &Node, path: &[String], defs: &mut Vec<Def>) {
        for c in &cat.children {
            if c.name == "category" {
                let mut p = path.to_vec();
                p.push(c.attr("name").unwrap_or("").to_owned());
                walk(c, &p, defs);
            } else if c.name == "element" {
                let Some(d) = c.child("definition") else {
                    continue;
                };
                let mut p = path.to_vec();
                p.push(c.attr("name").unwrap_or("").to_owned());
                let path = p.join("/");
                let mut texts: Vec<Text> = Vec::new();
                for t in d.all("dynamic_text") {
                    let uuid = t.attr("uuid").unwrap_or("").to_owned();
                    let text = Text {
                        uuid: uuid.clone(),
                        text: text_of(t.child("text")),
                        x: js_number(t.attr("x")),
                        y: js_number(t.attr("y")),
                    };
                    match texts.iter_mut().find(|e| e.uuid == uuid) {
                        Some(slot) => *slot = text,
                        None => texts.push(text),
                    }
                }
                let def = Def {
                    path: path.clone(),
                    link_type: d.attr("link_type").unwrap_or("").to_owned(),
                    terminals: d
                        .all("terminal")
                        .iter()
                        .map(|t| {
                            (
                                t.attr("uuid").unwrap_or("").to_owned(),
                                js_number(t.attr("x")),
                                js_number(t.attr("y")),
                            )
                        })
                        .collect(),
                    texts,
                    names: d
                        .all("name")
                        .iter()
                        .map(|n| n.text.trim().to_owned())
                        .collect(),
                };
                match defs.iter_mut().find(|e| e.path == path) {
                    Some(slot) => *slot = def,
                    None => defs.push(def),
                }
            }
        }
    }
    for col in root.children_named("collection") {
        walk(col, &[], &mut defs);
    }
    defs
}

fn is_junction(def: Option<&Def>, kind: &str) -> bool {
    JUNCTION.is_match(kind)
        || (def.is_some_and(|d| d.link_type == "terminal") && TERMINAL.is_match(kind))
        || FOLIO_LINK.is_match(kind)
}

fn is_plc_card(def: Option<&Def>, kind: &str) -> bool {
    PLC_TYPE.is_match(kind) || def.is_some_and(|d| d.names.iter().any(|n| PLC_NAME.is_match(n)))
}

struct El {
    uuid: String,
    kind: String,
    def: Option<usize>,
    info: HashMap<String, String>,
    /// Instance terminal ids, in order.
    term_ids: Vec<String>,
    dynamic: HashMap<String, String>,
    folio: f64,
    folio_title: String,
    folio_loc: String,
}

impl El {
    fn info(&self, name: &str) -> &str {
        self.info.get(name).map_or("", String::as_str)
    }
}

pub fn parse_qet(text: &str, file: &str) -> DrawingResult {
    let mut out = Collector::new(file, DrawingFormat::Qet);
    let root = match xml::parse(text) {
        Ok(root) => root,
        Err(error) => {
            out.error(0, format!("Not valid XML: {error}"));
            return out.result();
        }
    };
    if root.name != "project" {
        out.error(0, "Not a QElectroTech project (no <project> root)");
        return out.result();
    }
    let defs = definitions(&root);
    let project_loc = root
        .child("newdiagrams")
        .and_then(|n| n.child("inset"))
        .and_then(|i| i.attr("locmach"))
        .unwrap_or("")
        .to_owned();
    let mut els: Vec<El> = Vec::new();
    let mut el_index: HashMap<String, usize> = HashMap::new();
    // node = "<element uuid>#<terminal index>"
    let mut adjacency: HashMap<String, Vec<String>> = HashMap::new();
    let mut link = |a: &str, b: &str| {
        let ea = adjacency.entry(a.to_owned()).or_default();
        if !ea.iter().any(|x| x == b) {
            ea.push(b.to_owned());
        }
        let eb = adjacency.entry(b.to_owned()).or_default();
        if !eb.iter().any(|x| x == a) {
            eb.push(a.to_owned());
        }
    };
    for (di, dg) in root.children_named("diagram").enumerate() {
        let order = js_number(dg.attr("order"));
        let folio = if order.is_nan() || order == 0.0 {
            (di + 1) as f64
        } else {
            order
        };
        let mut term_owner: HashMap<String, (String, usize)> = HashMap::new();
        if let Some(elements) = dg.child("elements") {
            for e in elements.children_named("element") {
                let raw = e.attr("type").unwrap_or("");
                let kind = raw.strip_prefix("embed://").unwrap_or(raw).to_owned();
                let def = defs.iter().position(|d| d.path == kind).or_else(|| {
                    let tail = SCHEME.replace(&kind, "");
                    defs.iter().position(|d| d.path.ends_with(tail.as_ref()))
                });
                let mut info = HashMap::new();
                for i in e.all("elementInformation") {
                    info.insert(
                        i.attr("name").unwrap_or("").to_owned(),
                        i.text.trim().to_owned(),
                    );
                }
                let uuid = e.attr("uuid").unwrap_or("").to_owned();
                let mut term_ids = Vec::new();
                if let Some(terminals) = e.child("terminals") {
                    for (idx, t) in terminals.children_named("terminal").enumerate() {
                        let id = t.attr("id").unwrap_or("").to_owned();
                        term_owner.insert(id.clone(), (uuid.clone(), idx));
                        // A repeated id keeps its first index, as a JavaScript Map would.
                        if !term_ids.contains(&id) {
                            term_ids.push(id);
                        }
                    }
                }
                let mut dynamic = HashMap::new();
                for t in e.all("dynamic_elmt_text") {
                    if let Some(u) = t.attr("uuid").filter(|u| !u.is_empty()) {
                        dynamic.insert(u.to_owned(), text_of(t.child("text")));
                    }
                }
                // Title block "Location" (locmach, the `+` aspect); never "Installation"
                // (plant, the `=` aspect: the plant or build name, not a cabinet).
                let folio_loc = dg
                    .attr("locmach")
                    .filter(|s| !s.is_empty())
                    .map_or_else(|| project_loc.clone(), str::to_owned);
                let el = El {
                    uuid: uuid.clone(),
                    kind,
                    def,
                    info,
                    term_ids,
                    dynamic,
                    folio,
                    folio_title: dg.attr("title").unwrap_or("").to_owned(),
                    folio_loc,
                };
                match el_index.get(&uuid) {
                    Some(&i) => els[i] = el,
                    None => {
                        el_index.insert(uuid, els.len());
                        els.push(el);
                    }
                }
            }
        }
        let end = |el_id: Option<&str>, term: Option<&str>| -> Option<String> {
            let (Some(el_id), Some(term)) = (el_id.filter(|s| !s.is_empty()), term) else {
                // Old format: the terminal is the instance's terminal id, unique in the folio.
                let (owner, idx) = term_owner.get(term?)?;
                return Some(format!("{owner}#{idx}"));
            };
            let el = &els[*el_index.get(el_id)?];
            if let Some(def) = el.def.map(|d| &defs[d])
                && let Some(i) = def.terminals.iter().position(|t| t.0 == term)
            {
                return Some(format!("{el_id}#{i}"));
            }
            let i = el.term_ids.iter().position(|t| t == term)?;
            Some(format!("{el_id}#{i}"))
        };
        if let Some(conductors) = dg.child("conductors") {
            for c in conductors.children_named("conductor") {
                let e1 = c.attr("element1").filter(|s| !s.is_empty());
                let e2 = c.attr("element2").filter(|s| !s.is_empty());
                let a = end(e1, c.attr("terminal1"));
                let b = end(e2, c.attr("terminal2"));
                if let (Some(a), Some(b)) = (a, b) {
                    link(&a, &b);
                }
            }
        }
    }

    // The first element reached from a card terminal that is not a junction (breadth first,
    // never back into the card).
    let device_at = |start: &str, card: &str| -> Option<usize> {
        let mut seen: HashSet<String> = HashSet::from([start.to_owned()]);
        let mut frontier = vec![start.to_owned()];
        for _ in 0..64 {
            if frontier.is_empty() {
                break;
            }
            let mut next = Vec::new();
            for node in &frontier {
                for nb in adjacency.get(node).into_iter().flatten() {
                    if seen.contains(nb) {
                        continue;
                    }
                    seen.insert(nb.clone());
                    let el_id = nb.split('#').next().unwrap_or("");
                    if el_id == card {
                        continue;
                    }
                    let Some(&index) = el_index.get(el_id) else {
                        continue;
                    };
                    let el = &els[index];
                    if is_junction(el.def.map(|d| &defs[d]), &el.kind) {
                        // Every other terminal of a junction is on the same potential.
                        for i in 0..el.term_ids.len() {
                            let k = format!("{el_id}#{i}");
                            if seen.insert(k.clone()) {
                                next.push(k);
                            }
                        }
                        next.push(nb.clone());
                        continue;
                    }
                    return Some(index);
                }
            }
            frontier = next;
        }
        None
    };

    let mut row = 0;
    for card in &els {
        let Some(def) = card.def.map(|d| &defs[d]) else {
            continue;
        };
        if !is_plc_card(Some(def), &card.kind) {
            continue;
        }
        let card_name = card.info("label");
        let out_card =
            OUT_TYPE.is_match(&card.kind) || def.names.iter().any(|n| OUT_NAME.is_match(n));
        // Pin texts: the symbol's dynamic texts, overridden by the instance's.
        let pins: Vec<(String, f64, f64)> = def
            .texts
            .iter()
            .filter_map(|t| {
                let v = card
                    .dynamic
                    .get(&t.uuid)
                    .unwrap_or(&t.text)
                    .trim()
                    .to_owned();
                (PIN.is_match(t.text.trim()) || PIN.is_match(&v)).then_some((v, t.x, t.y))
            })
            .collect();
        for (ti, (_, tx, ty)) in def.terminals.iter().enumerate() {
            // The pin text nearest to the terminal on x, on the terminal's side of the card.
            let mut candidates: Vec<&(String, f64, f64)> = pins
                .iter()
                .filter(|p| sign(p.2) == sign(*ty) || *ty == 0.0)
                .collect();
            candidates.sort_by(|a, b| {
                (a.1 - tx)
                    .abs()
                    .partial_cmp(&(b.1 - tx).abs())
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            let Some(candidate) = candidates.first() else {
                continue;
            };
            if (candidate.1 - tx).abs() > 40.0 {
                continue;
            }
            row += 1;
            let pin = candidate.0.clone();
            if POWER_PIN.is_match(&pin) || !PIN.is_match(&pin) {
                out.spares += 1;
                continue;
            }
            let Some(device) = device_at(&format!("{}#{ti}", card.uuid), &card.uuid) else {
                out.spares += 1;
                continue;
            };
            let d = &els[device];
            let label = d.info("label");
            let (location, dev) = split_device_tag(label);
            let type_col = if type_from_address(&pin).is_some() {
                ""
            } else if pin.to_uppercase().starts_with("AI") {
                "AI"
            } else if pin.to_uppercase().starts_with("AO") {
                "AO"
            } else if out_card {
                "DO"
            } else {
                "DI"
            };
            let description = ["comment", "designation", "function", "description"]
                .iter()
                .map(|k| d.info(k))
                .find(|s| !s.is_empty())
                .unwrap_or("");
            let panel = [
                d.info("location"),
                &location,
                card.info("location"),
                &d.folio_loc,
            ]
            .into_iter()
            .find(|s| !s.is_empty())
            .unwrap_or("");
            let folio = crate::rules::js_number_text(d.folio);
            let page = if d.folio_title.is_empty() {
                folio
            } else {
                format!("{folio} · {}", d.folio_title)
            };
            let device_text = [
                label.to_owned(),
                if card_name.is_empty() {
                    String::new()
                } else {
                    format!("{card_name}:{pin}")
                },
            ]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" → ");
            out.add(
                row,
                Fields {
                    tag: if dev.is_empty() { label } else { &dev },
                    description,
                    type_col,
                    address: &pin,
                    panel,
                    page: &page,
                    device: &device_text,
                    ..Fields::default()
                },
            );
        }
    }
    out.result()
}

#[cfg(test)]
mod tests {
    use crate::parse_text;

    #[test]
    fn rejects_files_that_are_not_a_project() {
        assert!(
            parse_text("x.qet", "<definition/>").errors[0]
                .message
                .contains("Not a QElectroTech project")
        );
        assert!(
            parse_text("x.qet", "<project><diagram>").errors[0]
                .message
                .contains("Not valid XML")
        );
    }
}
