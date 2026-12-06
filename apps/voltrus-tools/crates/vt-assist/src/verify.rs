//! The quote check: an item the model made is kept only when the text it
//! quotes appears in the document, on the page it names.
//!
//! Matching ignores case, spacing and punctuation, so `3028  Voltage A-B`
//! matches `3028 voltage a–b`, and a number printed as `40 001` or `40,001`
//! matches `40001`. Pages without text (scans) can't be checked: their items
//! are kept at low confidence, unselected, with a note.

use serde::{Deserialize, Serialize};

use crate::proposal::{Confidence, ItemId, Locator, Proposal};

/// The text of one page, as the console extracted it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageText {
    /// From 1.
    pub n: u32,
    pub text: String,
}

/// What [`check_quote`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuoteCheck {
    Found,
    NotFound,
    /// The quote names a page the document doesn't have.
    NoSuchPage,
    /// The page has no text layer: a scan.
    Unverifiable,
    /// Nothing quoted, or too little to mean anything.
    Empty,
}

/// The shortest quote, in letters and digits, that counts as evidence.
const MIN_QUOTE: usize = 3;

/// Lower case, every run of characters that are neither letters nor digits
/// turned into one space, trimmed.
pub fn normalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut gap = false;
    for c in text.chars() {
        if c.is_alphanumeric() {
            if gap && !out.is_empty() {
                out.push(' ');
            }
            gap = false;
            out.extend(c.to_lowercase());
        } else {
            gap = true;
        }
    }
    out
}

/// [`normalize`] without the spaces: `40 001` and `40,001` become `40001`,
/// and a word broken across lines (`Volt-\nage`) joins again.
fn squash(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Whether `quote` appears in `haystack`.
pub fn contains_quote(haystack: &str, quote: &str) -> QuoteCheck {
    let needle = normalize(quote);
    if needle.chars().filter(|c| c.is_alphanumeric()).count() < MIN_QUOTE {
        return QuoteCheck::Empty;
    }
    if normalize(haystack).contains(&needle) || squash(haystack).contains(&squash(quote)) {
        QuoteCheck::Found
    } else {
        QuoteCheck::NotFound
    }
}

/// Whether `quote` is on page `page` of `pages` (any page with `None`).
pub fn check_quote(pages: &[PageText], page: Option<u32>, quote: &str) -> QuoteCheck {
    match page {
        Some(n) => match pages.iter().find(|candidate| candidate.n == n) {
            None => QuoteCheck::NoSuchPage,
            Some(found) if found.text.trim().is_empty() => QuoteCheck::Unverifiable,
            Some(found) => contains_quote(&found.text, quote),
        },
        None => {
            let mut result = QuoteCheck::NotFound;
            for candidate in pages {
                match contains_quote(&candidate.text, quote) {
                    QuoteCheck::Found => return QuoteCheck::Found,
                    QuoteCheck::Empty => return QuoteCheck::Empty,
                    _ => {}
                }
                if candidate.text.trim().is_empty() {
                    result = QuoteCheck::Unverifiable;
                }
            }
            result
        }
    }
}

/// An item removed by [`verify_quotes`], and why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dropped {
    pub item: ItemId,
    pub check: QuoteCheck,
}

/// Note put on items from pages without text.
pub const SCANNED_NOTE: &str = "From a scanned page, check it";

/// Check every citation of document `doc` against its pages. An item is
/// kept when each of its citations of `doc` is found; it is dropped when one
/// isn't (or names a missing page, or quotes nothing), and capped at low
/// confidence with [`SCANNED_NOTE`] when its page has no text. Items without
/// a citation of `doc` are left alone. Returns what was dropped, for the
/// proposal's notes.
pub fn verify_quotes(proposal: &mut Proposal, doc: usize, pages: &[PageText]) -> Vec<Dropped> {
    let mut dropped = Vec::new();
    for group in &mut proposal.groups {
        group.items.retain_mut(|item| {
            let mut scanned = false;
            for citation in item.citations.iter().filter(|c| c.doc == doc) {
                let page = match citation.at {
                    Locator::Page { page } => Some(page),
                    _ => None,
                };
                match check_quote(pages, page, &citation.quote) {
                    QuoteCheck::Found => {}
                    QuoteCheck::Unverifiable => scanned = true,
                    check => {
                        dropped.push(Dropped {
                            item: item.id,
                            check,
                        });
                        return false;
                    }
                }
            }
            if scanned {
                item.confidence = Confidence::Low;
                item.note = Some(match item.note.take() {
                    Some(note) => format!("{SCANNED_NOTE}. {note}"),
                    None => SCANNED_NOTE.to_owned(),
                });
            }
            true
        });
    }
    if !dropped.is_empty() {
        proposal.notes.push(format!(
            "{} {} left out: the quoted text isn't in the document",
            dropped.len(),
            if dropped.len() == 1 { "item" } else { "items" }
        ));
    }
    dropped
}

#[cfg(test)]
mod tests {
    use vt_protocol::{Area, DataType, RegisterBlock};

    use super::*;
    use crate::proposal::{
        Change, Citation, Group, Item, PointDraft, ProposalId, ProposalOrigin, Summary, Target,
    };

    fn pages() -> Vec<PageText> {
        vec![
            PageText {
                n: 12,
                text: "Register  Name          Type\n3028    Voltage A–B   FLOAT32\n40,001 Current"
                    .into(),
            },
            PageText {
                n: 13,
                text: "Frequency is stored in reg-\nister 3110 (Hz)".into(),
            },
            PageText {
                n: 14,
                text: "   \n".into(),
            },
        ]
    }

    #[test]
    fn normalizes_case_spacing_and_punctuation() {
        assert_eq!(normalize("  3028  Voltage A-B, (V) "), "3028 voltage a b v");
        assert_eq!(normalize("Ä°C"), "ä c");
    }

    #[test]
    fn finds_quotes_on_their_page() {
        let pages = pages();
        assert_eq!(
            check_quote(&pages, Some(12), "3028 voltage a-b"),
            QuoteCheck::Found
        );
        assert_eq!(check_quote(&pages, Some(12), "40001"), QuoteCheck::Found);
        assert_eq!(
            check_quote(&pages, Some(13), "register 3110"),
            QuoteCheck::Found
        );
        // On the document, but not on the page named.
        assert_eq!(
            check_quote(&pages, Some(13), "3028 Voltage"),
            QuoteCheck::NotFound
        );
        assert_eq!(check_quote(&pages, None, "3028 Voltage"), QuoteCheck::Found);
        assert_eq!(
            check_quote(&pages, Some(99), "3028"),
            QuoteCheck::NoSuchPage
        );
        assert_eq!(
            check_quote(&pages, Some(14), "3203 Energy"),
            QuoteCheck::Unverifiable
        );
        assert_eq!(check_quote(&pages, Some(12), " - "), QuoteCheck::Empty);
        // Invented.
        assert_eq!(
            check_quote(&pages, Some(12), "3029 Voltage B-C"),
            QuoteCheck::NotFound
        );
    }

    fn point(id: u32, page: u32, quote: &str) -> Item {
        Item::new(
            ItemId(id),
            Change::Point {
                target: Target::New { item: ItemId(0) },
                point: PointDraft::Modbus {
                    block: RegisterBlock {
                        name: format!("p{id}"),
                        area: Area::Holding,
                        start: 3027,
                        count: 1,
                        data_type: DataType::F32,
                        unit: String::new(),
                        scale: 1.0,
                        offset: 0.0,
                    },
                    documented_address: None,
                    word_order: None,
                },
            },
            Confidence::High,
        )
        .cite(Citation {
            doc: 0,
            at: Locator::Page { page },
            quote: quote.into(),
        })
    }

    #[test]
    fn drops_invented_items_and_caps_scanned_ones() {
        let mut proposal = Proposal::new(ProposalId(1), ProposalOrigin::Chat);
        let summary = Item::new(
            ItemId(9),
            Change::DeviceSummary(Summary::default()),
            Confidence::High,
        );
        proposal.groups.push(Group {
            title: "PM5560".into(),
            protocol: None,
            items: vec![
                point(1, 12, "3028 Voltage A-B"),
                point(2, 12, "3029 Voltage B-C"),
                point(3, 14, "3203 Energy"),
                point(4, 40, "anything"),
                summary,
            ],
        });
        let dropped = verify_quotes(&mut proposal, 0, &pages());
        assert_eq!(
            dropped,
            [
                Dropped {
                    item: ItemId(2),
                    check: QuoteCheck::NotFound
                },
                Dropped {
                    item: ItemId(4),
                    check: QuoteCheck::NoSuchPage
                },
            ]
        );
        let kept: Vec<ItemId> = proposal.items().map(|item| item.id).collect();
        assert_eq!(kept, [ItemId(1), ItemId(3), ItemId(9)]);
        let scanned = proposal.item(ItemId(3)).unwrap();
        assert_eq!(scanned.confidence, Confidence::Low);
        assert_eq!(scanned.note.as_deref(), Some(SCANNED_NOTE));
        assert!(!scanned.is_selected());
        assert_eq!(proposal.notes.len(), 1);
    }
}
