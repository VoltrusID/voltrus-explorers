//! DBC: a CAN client that decodes with the file, and one point per signal.
//! Parsed by `mt-can`, the same parser the engine decodes frames with.

use std::collections::HashMap;

use mt_can::Dbc;
use vt_protocol::{CAN_VIRTUAL_BUS, CanAdapter, CanClientSpec, CanDbc, Protocol, SessionSpec};

use super::{clip, count};
use crate::proposal::{
    Change, Citation, Confidence, Group, Item, ItemId, Locator, PointDraft, Proposal, Target,
};

pub fn read(text: &str, stem: &str, proposal: &mut Proposal) -> Result<(), String> {
    let dbc = Dbc::parse(text).map_err(|error| error.to_string())?;
    let lines = signal_lines(text);
    let file = proposal.sources[0].name.clone();
    let connection = ItemId(0);
    let mut items = vec![
        Item::new(
            connection,
            Change::NewConnection {
                name: stem.to_owned(),
                spec: SessionSpec::CanClient(CanClientSpec {
                    adapter: CanAdapter::Virtual {
                        bus: CAN_VIRTUAL_BUS.into(),
                    },
                    dbc: CanDbc::File {
                        name: file,
                        text: text.to_owned(),
                    },
                    ..CanClientSpec::default()
                }),
                document_host: None,
            },
            Confidence::High,
        )
        .with_note("Listens on the in-app virtual bus until you edit it to choose your CAN adapter and bit rate"),
    ];
    let mut multiplexed = 0;
    for message in &dbc.messages {
        for signal in &message.signals {
            let id = ItemId(u32::try_from(items.len()).unwrap_or(u32::MAX));
            let mut item = Item::new(
                id,
                Change::Point {
                    target: Target::New { item: connection },
                    point: PointDraft::Can {
                        message_id: message.id,
                        message: message.name.clone(),
                        signal: signal.name.clone(),
                        unit: signal.unit.clone(),
                    },
                },
                Confidence::High,
            );
            if let Some((line, quote)) = lines.get(&(message.id, signal.name.as_str())) {
                item = item.cite(Citation {
                    doc: 0,
                    at: Locator::Line { line: *line },
                    quote: clip(quote, 160),
                });
            }
            if let Some(mux) = signal.mux_label() {
                multiplexed += 1;
                item = item.with_note(format!("Multiplexed: decoded when {mux}"));
            }
            items.push(item);
        }
    }
    if dbc.skipped > 0 {
        proposal.notes.push(format!(
            "Skipped {} the CAN parser doesn't use",
            count(dbc.skipped, "line")
        ));
    }
    for warning in dbc.warnings.iter().take(5) {
        proposal
            .notes
            .push(format!("Line {}: {}", warning.line, warning.message));
    }
    if multiplexed > 0 {
        proposal.notes.push(format!(
            "Multiplexed: {}, decoded only when their multiplexor matches",
            count(multiplexed, "signal")
        ));
    }
    proposal.groups.push(Group {
        title: format!(
            "{} · {}",
            count(dbc.messages.len(), "message"),
            count(dbc.signal_count(), "signal")
        ),
        protocol: Some(Protocol::Can),
        items,
    });
    Ok(())
}

/// The line (from 1) and text of every `SG_` line, by message id and signal.
fn signal_lines(text: &str) -> HashMap<(u32, &str), (u32, &str)> {
    let mut lines = HashMap::new();
    let mut message = None;
    for (index, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("BO_ ") {
            message = rest
                .split_whitespace()
                .next()
                .and_then(|id| id.parse::<u64>().ok())
                // Extended ids carry bit 31 in the file; mt-can strips it.
                .map(|id| (id & 0x1FFF_FFFF) as u32);
        } else if let (Some(id), Some(rest)) = (message, trimmed.strip_prefix("SG_ ")) {
            if let Some(name) = rest.split_whitespace().next() {
                let number = u32::try_from(index + 1).unwrap_or(u32::MAX);
                lines.insert((id, name), (number, trimmed));
            }
        } else if trimmed.is_empty() {
            message = None;
        }
    }
    lines
}
