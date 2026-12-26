//! Matching for the command palette and pickers.
//!
//! Words first: every word of the query has to match a word of the text, as
//! the whole word, its start, or (three letters and more) inside it. A whole
//! word beats a word's start, which beats a match inside a word. Only a
//! one-word query that matches no word may still match letters spread over
//! the text, and only when they line up with its word starts ("mbs" for
//! "Modbus Simulator"), so a query like "ai capa" lists nothing rather than
//! every entry that happens to contain an "a" and an "i".

/// Points for one query word matching a text word.
const WHOLE_WORD: i32 = 12;
const WORD_START: i32 = 8;
/// A query word matching where several text words run together ("opcua"
/// for "OPC UA", "ethernetip" for "EtherNet/IP").
const JOINED_WORDS: i32 = 6;
const INSIDE_WORD: i32 = 3;
/// The shortest query word that may match inside a text word.
const INSIDE_MIN: usize = 3;
/// Bonus when the first query word matches the text's first word.
const FIRST_WORD: i32 = 4;

/// Score how well `query` matches `text`. `None` when it doesn't match;
/// higher is better.
pub fn score(query: &str, text: &str) -> Option<i32> {
    score_fields(query, &[(text, 1)])
}

/// Score `query` against several fields of one entry, each with a weight
/// (an entry's title above its keywords above its description). Every query
/// word has to match a word in some field; each counts where it matches
/// best. The query is split into words as the text is, so a title typed as it
/// reads finds itself ("EtherNet/IP", "IPC-CFX").
pub fn score_fields(query: &str, fields: &[(&str, i32)]) -> Option<i32> {
    let query = query.trim();
    let words = text_words(query);
    if words.is_empty() {
        // Nothing typed matches everything; signs alone match where they stand.
        return fields
            .iter()
            .any(|(text, _)| text.contains(query))
            .then_some(0);
    }
    let fields: Vec<(Vec<String>, i32)> = fields
        .iter()
        .map(|(text, weight)| (text_words(text), *weight))
        .collect();
    let mut total = 0;
    for (index, word) in words.iter().enumerate() {
        let best = fields
            .iter()
            .filter_map(|(text, weight)| word_score(word, text, index == 0).map(|s| s * weight))
            .max();
        match best {
            Some(points) => total += points,
            // One word that matches no word: letters on the first field's
            // word starts, or nothing.
            None if words.len() == 1 => {
                let (text, weight) = fields.first()?;
                total += initials(word, text)? * weight;
            }
            None => return None,
        }
    }
    // Prefer shorter texts among equal matches.
    let length: usize = fields
        .first()
        .map_or(0, |(text, _)| text.iter().map(String::len).sum());
    Some(total * 16 - i32::try_from(length.min(256)).unwrap_or(256) / 8)
}

/// A text's words, lowercased: runs of letters and digits ("EtherNet/IP" is
/// "ethernet" and "ip", "S7" stays "s7").
fn text_words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .take(64)
        .map(str::to_lowercase)
        .collect()
}

/// How well `word` matches one of `text`'s words; `first`: the query's first
/// word, which earns a bonus on the text's first word.
fn word_score(word: &str, text: &[String], first: bool) -> Option<i32> {
    let mut best: Option<i32> = None;
    for (position, candidate) in text.iter().enumerate() {
        let points = if candidate == word {
            WHOLE_WORD
        } else if candidate.starts_with(word) {
            WORD_START
        } else if word.len() >= INSIDE_MIN && candidate.contains(word) {
            INSIDE_WORD
        } else if word.len() > candidate.len()
            && word.starts_with(candidate.as_str())
            && joined(&text[position..]).starts_with(word)
        {
            JOINED_WORDS
        } else {
            continue;
        };
        let bonus = if first && position == 0 {
            FIRST_WORD
        } else {
            0
        };
        best = best.max(Some(points + bonus));
    }
    best
}

fn joined(words: &[String]) -> String {
    words.concat()
}

/// `word` as the starts of two or more of `text`'s words, in order: "ms"
/// for "Modbus Simulator", "nms" for "New Modbus simulator". Each word gives
/// the run of remaining letters its start matches.
fn initials(word: &str, text: &[String]) -> Option<i32> {
    let wanted: Vec<char> = word.chars().collect();
    if wanted.len() < 2 {
        return None;
    }
    let mut taken = 0;
    let mut used = 0;
    for candidate in text {
        if taken == wanted.len() {
            break;
        }
        let run = candidate
            .chars()
            .zip(&wanted[taken..])
            .take_while(|(have, want)| have == *want)
            .count();
        if run > 0 {
            taken += run;
            used += 1;
        }
    }
    (taken == wanted.len() && used >= 2).then(|| 2 * i32::try_from(taken).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::{score, score_fields};

    #[test]
    fn whole_words_beat_word_starts_beat_insides() {
        let whole = score("bus", "New CAN bus simulator").unwrap();
        let start = score("bus", "Show business hours").unwrap();
        let inside = score("bus", "New Modbus connection").unwrap();
        assert!(whole > start && start > inside, "{whole} {start} {inside}");
    }

    #[test]
    fn every_query_word_has_to_match_a_word() {
        assert!(score("new modbus", "New Modbus connection…").is_some());
        assert!(score("modbus new", "New Modbus connection…").is_some());
        assert_eq!(score("ai capa", "New BACnet device simulator…"), None);
        assert_eq!(score("ai capa", "Send NATS request"), None);
    }

    #[test]
    fn scattered_letters_are_not_a_match() {
        // "a" and "i" are in "BACnet device simulator", but at no word start.
        assert_eq!(score("ai", "New BACnet device simulator…"), None);
        assert_eq!(score("capa", "New MTConnect agent simulator…"), None);
        assert_eq!(score("xyz", "Modbus"), None);
        assert_eq!(score("sm", "Modbus"), None, "order matters");
    }

    #[test]
    fn letters_on_word_starts_still_match() {
        assert!(score("ms", "Modbus Simulator").is_some());
        assert!(score("nms", "New Modbus simulator").is_some());
        assert!(score("ns", "New simulator").is_some());
        assert_eq!(score("mbs", "remote member status"), None);
        // Letters inside a word don't line up.
        assert_eq!(score("mbs", "Modbus Simulator"), None);
    }

    #[test]
    fn words_that_run_together_match() {
        assert!(score("opcua", "New OPC UA connection…").is_some());
        assert!(score("ethernetip", "New EtherNet/IP connection…").is_some());
        assert!(score("opc", "New OPC UA connection…").is_some());
    }

    #[test]
    fn the_title_counts_more_than_the_description() {
        let title = score_fields("trend", &[("Show trend", 3), ("", 1)]).unwrap();
        let detail = score_fields("trend", &[("Serial demo", 3), ("lines into trends", 1)]);
        assert!(title > detail.unwrap(), "{title} vs {detail:?}");
    }

    #[test]
    fn a_title_typed_as_it_reads_finds_itself() {
        for title in [
            "Start the EtherNet/IP demo",
            "Start the SECS/GEM demo",
            "Start the IPC-CFX demo",
            "New OPC UA connection…",
            "PLC 192.168.1.10:502 (line 2)",
            "—",
        ] {
            assert!(score(title, title).is_some(), "{title}");
        }
        assert!(score("ethernet/", "Start the EtherNet/IP demo").is_some());
        assert!(score("opc-ua", "New OPC UA connection…").is_some());
        assert_eq!(score("/", "Start the MQTT demo"), None);
        assert_eq!(score("secs/gem", "Start the EtherNet/IP demo"), None);
    }

    #[test]
    fn empty_queries_match_everything() {
        assert_eq!(score("", "anything"), Some(0));
        assert_eq!(score("   ", "anything"), Some(0));
        assert!(score("DARK", "Voltrus dark theme").is_some());
    }
}
