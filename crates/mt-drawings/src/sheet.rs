//! The first worksheet of an Excel workbook (.xlsx, .xlsm, .xls) or OpenDocument sheet, as
//! rows of text.

use std::io::Cursor;

use calamine::{Data, Reader, open_workbook_auto_from_rs};

const MAX_ROWS: usize = 25_000;

fn text(cell: &Data) -> String {
    match cell {
        Data::Empty | Data::Error(_) => String::new(),
        Data::String(s) => s.clone(),
        Data::Float(f) => number(*f),
        Data::Int(i) => i.to_string(),
        Data::Bool(b) => if *b { "TRUE" } else { "FALSE" }.to_owned(),
        Data::DateTime(d) => number(d.as_f64()),
        Data::DateTimeIso(s) | Data::DurationIso(s) => s.clone(),
    }
}

/// Integers without a decimal point; others rounded to 10 decimals, as spreadsheets show them.
fn number(f: f64) -> String {
    if f.fract() == 0.0 && f.abs() < 1e15 {
        format!("{f:.0}")
    } else {
        let rounded = (f * 1e10).round() / 1e10;
        format!("{rounded}")
    }
}

pub fn rows(bytes: &[u8]) -> Result<Vec<Vec<String>>, String> {
    let mut book =
        open_workbook_auto_from_rs(Cursor::new(bytes.to_vec())).map_err(|e| e.to_string())?;
    let range = book
        .worksheet_range_at(0)
        .ok_or("The workbook has no worksheet")?
        .map_err(|e| e.to_string())?;
    // Keep the sheet's own columns: a header that starts in column C stays in column C.
    let (_, first_col) = range.start().unwrap_or((0, 0));
    let pad = first_col as usize;
    Ok(range
        .rows()
        .take(MAX_ROWS)
        .map(|row| {
            std::iter::repeat_n(String::new(), pad)
                .chain(row.iter().map(text))
                .collect()
        })
        .collect())
}
