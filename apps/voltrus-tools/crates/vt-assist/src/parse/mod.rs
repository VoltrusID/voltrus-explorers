//! Deterministic parsers: a structured document in, a [`Proposal`] out, with
//! no model and no network. Every item they make is `High` confidence unless
//! the document leaves something open (a table's register numbering), and
//! cites the line, node, section or row it came from. What a parser reads
//! but can't propose goes in [`Proposal::notes`].

mod dbc;
mod ede;
mod eds;
mod gsdml;
mod nodeset;
pub mod table;
mod xml;

use std::fmt;

use crate::detect::{DocKind, decode_text, detect};
use crate::proposal::{Change, DocRef, Proposal, ProposalId, ProposalOrigin};

/// Why a file gave no proposal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImportError {
    /// Only the model reads it (PDF, image), or its table headers weren't
    /// recognised: it needs the assistant service.
    NeedsModel { kind: DocKind, reason: String },
    /// Not a document the assistant knows.
    Unknown,
    /// The file is broken.
    Invalid { kind: DocKind, message: String },
    /// Read fine, but nothing in it to propose.
    Empty { kind: DocKind },
}

impl fmt::Display for ImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NeedsModel { reason, .. } => f.write_str(reason),
            Self::Unknown => f.write_str(
                "Voltrus Tools doesn't know this kind of file. It reads DBC, EDS, OPC UA NodeSet, BACnet EDE, GSDML, CSV and Excel files",
            ),
            Self::Invalid { kind, message } => {
                write!(f, "This {} can't be read: {message}", kind.name())
            }
            Self::Empty { kind } => write!(f, "This {} has nothing to import", kind.name()),
        }
    }
}

impl std::error::Error for ImportError {}

/// Read `bytes`, from a file called `name`, into a proposal numbered `id`.
pub fn import(name: &str, bytes: &[u8], id: ProposalId) -> Result<Proposal, ImportError> {
    let kind = detect(name, bytes);
    let mut proposal = Proposal::new(id, ProposalOrigin::Parser);
    proposal.sources.push(DocRef::new(name, bytes, kind));
    let stem = stem(name);
    let invalid = |message: String| ImportError::Invalid { kind, message };
    match kind {
        DocKind::Dbc => dbc::read(&decode_text(bytes), &stem, &mut proposal).map_err(invalid)?,
        DocKind::Eds => eds::read(&decode_text(bytes), &stem, &mut proposal).map_err(invalid)?,
        DocKind::Ede => ede::read(&decode_text(bytes), &stem, &mut proposal).map_err(invalid)?,
        DocKind::NodeSet => {
            nodeset::read(&decode_text(bytes), &stem, &mut proposal).map_err(invalid)?;
        }
        DocKind::Gsdml => {
            gsdml::read(&decode_text(bytes), &stem, &mut proposal).map_err(invalid)?;
        }
        DocKind::Csv | DocKind::Spreadsheet => table::read(kind, bytes, &stem, &mut proposal)?,
        DocKind::Pdf | DocKind::Image => {
            return Err(ImportError::NeedsModel {
                kind,
                reason: format!(
                    "Reading a {} needs the assistant service, which is coming soon",
                    if kind == DocKind::Pdf { "PDF" } else { "photo" }
                ),
            });
        }
        DocKind::Unknown => return Err(ImportError::Unknown),
    }
    if !proposal
        .items()
        .any(|item| !matches!(item.change, Change::NewConnection { .. }))
    {
        return Err(ImportError::Empty { kind });
    }
    Ok(proposal)
}

/// The file name without its folder and extension, for connection names.
fn stem(name: &str) -> String {
    let file = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    if stem.trim().is_empty() {
        "Imported device".to_owned()
    } else {
        stem.trim().to_owned()
    }
}

/// `text` cut to `max` characters, for quotes.
fn clip(text: &str, max: usize) -> String {
    let text = text.trim();
    match text.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_owned(),
    }
}

/// `n thing` or `n things`.
fn count(n: usize, thing: &str) -> String {
    if n == 1 {
        return format!("1 {thing}");
    }
    match thing.strip_suffix('y') {
        Some(stem) if !stem.ends_with(['a', 'e', 'o', 'u']) => format!("{n} {stem}ies"),
        _ => format!("{n} {thing}s"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_errors() {
        assert_eq!(stem("/x/y/PM5560 regs.v2.csv"), "PM5560 regs.v2");
        assert_eq!(stem("C:\\a\\.csv"), "Imported device");
        assert_eq!(clip("abcdef", 3), "abc…");
        assert_eq!(count(2, "signal"), "2 signals");
        assert_eq!(count(2, "assembly"), "2 assemblies");
        assert_eq!(count(3, "key"), "3 keys");
        let pdf = import("manual.pdf", b"%PDF-1.7", ProposalId(1)).unwrap_err();
        assert!(matches!(
            pdf,
            ImportError::NeedsModel {
                kind: DocKind::Pdf,
                ..
            }
        ));
        assert_eq!(
            import("x.bin", b"\0\0", ProposalId(1)).unwrap_err(),
            ImportError::Unknown
        );
    }
}
