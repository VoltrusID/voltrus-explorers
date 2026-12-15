//! RFC 4180 CSV with the delimiter (`,`, `;` or tab) guessed from the first line.

/// Rows of a CSV or tab-separated text; blank rows left out.
pub fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let src = text.strip_prefix('\u{feff}').unwrap_or(text);
    // The first line that is not a "# " comment decides the delimiter.
    let first = src
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .find(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'))
        .unwrap_or("");
    let mut counts = [(',', 0usize), (';', 0), ('\t', 0)];
    let mut quoted = false;
    for c in first.chars() {
        if c == '"' {
            quoted = !quoted;
        } else if !quoted && let Some(slot) = counts.iter_mut().find(|(d, _)| *d == c) {
            slot.1 += 1;
        }
    }
    // The most frequent; on a tie the first of `,`, `;`, tab.
    let mut best = counts[0];
    for slot in counts {
        if slot.1 > best.1 {
            best = slot;
        }
    }
    let delimiter = if best.1 > 0 { best.0 } else { ',' };

    let chars: Vec<char> = src.chars().collect();
    let mut rows = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if quoted {
            if c == '"' {
                if chars.get(i + 1) == Some(&'"') {
                    field.push('"');
                    i += 1;
                } else {
                    quoted = false;
                }
            } else {
                field.push(c);
            }
            i += 1;
            continue;
        }
        if c == '"' && field.is_empty() {
            quoted = true;
        } else if c == delimiter {
            row.push(std::mem::take(&mut field));
        } else if c == '\n' || c == '\r' {
            if c == '\r' && chars.get(i + 1) == Some(&'\n') {
                i += 1;
            }
            row.push(std::mem::take(&mut field));
            rows.push(std::mem::take(&mut row));
        } else {
            field.push(c);
        }
        i += 1;
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows.retain(|r| r.iter().any(|c| !c.trim().is_empty()));
    rows
}

/// One CSV field, quoted when it has to be.
pub fn quote(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) || field.starts_with(' ') || field.ends_with(' ') {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guesses_the_delimiter_and_reads_quotes() {
        let rows = parse_csv("a;b;c\r\n1;\"x; \"\"y\"\"\";3\n\n");
        assert_eq!(rows, vec![vec!["a", "b", "c"], vec!["1", "x; \"y\"", "3"]]);
        let rows = parse_csv("# note, here\nA\tB\n1\t2");
        assert_eq!(rows[1], vec!["A", "B"]);
        assert_eq!(quote("a,b"), "\"a,b\"");
    }
}
