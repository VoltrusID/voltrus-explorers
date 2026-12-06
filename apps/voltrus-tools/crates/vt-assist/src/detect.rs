//! What a dropped file is: from its extension and a sniff of its content
//! (magic bytes, the XML root element, an INI `[File]` section, `BO_`
//! lines). Content wins over the extension when they disagree, so a `.txt`
//! DBC is still a DBC and a `.xml` that is not a NodeSet or GSDML is
//! [`DocKind::Unknown`].

use serde::{Deserialize, Serialize};

/// The kinds of document the assistant reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocKind {
    /// CAN database (`VERSION`, `BO_`, `SG_`).
    Dbc,
    /// EtherNet/IP electronic data sheet (INI with `[File]` and `[Device]`).
    Eds,
    /// OPC UA NodeSet2 XML (root `UANodeSet`).
    NodeSet,
    /// BACnet engineering data exchange (`;`-separated, EDE header).
    Ede,
    /// PROFINET GSDML (root `ISO15745Profile`).
    Gsdml,
    /// A table as text: CSV, TSV, `;`-separated.
    Csv,
    /// A spreadsheet: xlsx, xlsm, xls, ods.
    Spreadsheet,
    /// A PDF, with or without a text layer.
    Pdf,
    /// A photo or screenshot (PNG, JPEG, GIF, WebP, TIFF).
    Image,
    Unknown,
}

impl DocKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Dbc => "CAN database (DBC)",
            Self::Eds => "EtherNet/IP EDS",
            Self::NodeSet => "OPC UA NodeSet",
            Self::Ede => "BACnet EDE",
            Self::Gsdml => "PROFINET GSDML",
            Self::Csv => "CSV table",
            Self::Spreadsheet => "Spreadsheet",
            Self::Pdf => "PDF",
            Self::Image => "Image",
            Self::Unknown => "Unknown file",
        }
    }

    /// Read by a parser in this crate: works offline, costs nothing and
    /// needs no consent. CSV and spreadsheets count when their headers are
    /// recognised (see the table module); otherwise they need the model.
    pub fn is_structured(self) -> bool {
        matches!(
            self,
            Self::Dbc | Self::Eds | Self::NodeSet | Self::Ede | Self::Gsdml
        )
    }

    /// Tables the app reads itself once it knows which column is which.
    pub fn is_table(self) -> bool {
        matches!(self, Self::Csv | Self::Spreadsheet)
    }

    /// Only the model can read these (through the console).
    pub fn needs_model(self) -> bool {
        matches!(self, Self::Pdf | Self::Image)
    }
}

/// How many bytes the sniff looks at.
const SNIFF: usize = 64 * 1024;

/// What `bytes`, from a file called `name`, is.
pub fn detect(name: &str, bytes: &[u8]) -> DocKind {
    let ext = extension(name);
    if let Some(kind) = binary_kind(bytes, &ext) {
        return kind;
    }
    let head = decode_text(&bytes[..bytes.len().min(SNIFF)]);
    let text = head.trim_start_matches('\u{feff}').trim_start();
    if text.starts_with('<') {
        return match xml_root(text) {
            Some("UANodeSet") => DocKind::NodeSet,
            Some("ISO15745Profile") => DocKind::Gsdml,
            _ => DocKind::Unknown,
        };
    }
    if looks_like_dbc(text) {
        return DocKind::Dbc;
    }
    if looks_like_eds(text) {
        return DocKind::Eds;
    }
    if looks_like_ede(text) {
        return DocKind::Ede;
    }
    match ext.as_str() {
        "csv" | "tsv" | "txt" | "tab" if looks_like_table(text) => DocKind::Csv,
        "dbc" => DocKind::Dbc,
        "eds" => DocKind::Eds,
        _ => DocKind::Unknown,
    }
}

fn extension(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default()
}

fn binary_kind(bytes: &[u8], ext: &str) -> Option<DocKind> {
    let trimmed = bytes
        .iter()
        .position(|byte| !byte.is_ascii_whitespace())
        .map_or(&bytes[..0], |start| &bytes[start..]);
    if trimmed.starts_with(b"%PDF") {
        return Some(DocKind::Pdf);
    }
    let image = bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(&[0xFF, 0xD8, 0xFF])
        || bytes.starts_with(b"GIF87a")
        || bytes.starts_with(b"GIF89a")
        || (bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"))
        || bytes.starts_with(b"II*\0")
        || bytes.starts_with(b"MM\0*");
    if image {
        return Some(DocKind::Image);
    }
    // xlsx, xlsm and ods are zip archives; xls is an OLE compound file.
    let zip = bytes.starts_with(b"PK\x03\x04");
    let ole = bytes.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]);
    match ext {
        "xlsx" | "xlsm" | "xlsb" | "ods" if zip => Some(DocKind::Spreadsheet),
        "xls" if ole => Some(DocKind::Spreadsheet),
        _ if zip || ole => Some(DocKind::Unknown),
        _ => None,
    }
}

/// Text of a file in UTF-8, UTF-16 (with a byte order mark) or, failing
/// those, Windows-1252, the usual encoding of EDS and EDE files written on
/// Windows. Never fails: bytes that fit no encoding become their Latin-1
/// characters.
pub fn decode_text(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return utf16(rest, u16::from_le_bytes);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return utf16(rest, u16::from_be_bytes);
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        // A sniff may cut a multi-byte character in two.
        Err(error) if error.error_len().is_none() => {
            String::from_utf8_lossy(&bytes[..error.valid_up_to()]).into_owned()
        }
        Err(_) => bytes.iter().map(|&byte| windows_1252(byte)).collect(),
    }
}

fn utf16(bytes: &[u8], word: fn([u8; 2]) -> u16) -> String {
    let (pairs, _) = bytes.as_chunks::<2>();
    let words = pairs.iter().map(|&pair| word(pair));
    char::decode_utf16(words)
        .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

fn windows_1252(byte: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž',
        '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}',
        'ž', 'Ÿ',
    ];
    match byte {
        0x80..=0x9F => HIGH[usize::from(byte - 0x80)],
        _ => char::from(byte),
    }
}

/// The name of the first element, past the prolog, comments and doctype,
/// without its namespace prefix.
fn xml_root(text: &str) -> Option<&str> {
    let mut rest = text;
    loop {
        rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix("<?") {
            rest = &after[after.find("?>")? + 2..];
        } else if let Some(after) = rest.strip_prefix("<!--") {
            rest = &after[after.find("-->")? + 3..];
        } else if let Some(after) = rest.strip_prefix("<!") {
            rest = &after[after.find('>')? + 1..];
        } else {
            let after = rest.strip_prefix('<')?;
            let end = after
                .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
                .unwrap_or(after.len());
            let name = &after[..end];
            return Some(name.rsplit_once(':').map_or(name, |(_, local)| local));
        }
    }
}

fn looks_like_dbc(text: &str) -> bool {
    let mut version = false;
    let mut bus = false;
    for line in text.lines().take(4000) {
        let line = line.trim_start();
        if line.starts_with("VERSION \"") || line == "VERSION" {
            version = true;
        }
        if line.starts_with("BS_:") || line.starts_with("NS_ :") || line.starts_with("NS_:") {
            bus = true;
        }
        if line.starts_with("BO_ ") && line.split_whitespace().nth(1).is_some_and(is_number) {
            return true;
        }
    }
    version && bus
}

fn is_number(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

fn looks_like_eds(text: &str) -> bool {
    let mut file = false;
    let mut device = false;
    for line in text.lines().take(400) {
        let line = line.trim();
        if line.eq_ignore_ascii_case("[File]") {
            file = true;
        }
        if line.eq_ignore_ascii_case("[Device]") {
            device = true;
        }
    }
    file && device
}

/// EDE files start with the B.I.G.-EU header (`#Engineering-Data-Exchange`)
/// or carry its column header (`keyname;device obj.-instance;object-name;…`).
fn looks_like_ede(text: &str) -> bool {
    text.lines().take(40).any(|line| {
        let lower = line.to_ascii_lowercase();
        lower.starts_with("#engineering-data-exchange")
            || (lower.contains("object-type")
                && lower.contains("object-instance")
                && lower.contains(';'))
    })
}

/// At least two lines with the same number (two or more) of one separator.
fn looks_like_table(text: &str) -> bool {
    let lines: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .take(20)
        .collect();
    if lines.len() < 2 {
        return false;
    }
    [',', ';', '\t', '|'].iter().any(|&sep| {
        let count = |line: &str| line.matches(sep).count();
        let first = count(lines[0]);
        first >= 1
            && lines[1..]
                .iter()
                .filter(|line| count(line) == first)
                .count()
                >= 1
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_decides() {
        let dbc = "VERSION \"\"\n\nNS_ :\n\nBS_:\n\nBU_: ECU\n\nBO_ 100 Engine: 8 ECU\n SG_ Rpm : 0|16@1+ (0.25,0) [0|16383] \"rpm\" Vector__XXX\n";
        assert_eq!(detect("engine.dbc", dbc.as_bytes()), DocKind::Dbc);
        assert_eq!(detect("engine.txt", dbc.as_bytes()), DocKind::Dbc);
        let eds = "$ EZ-EDS\n[File]\n DescText = \"x\";\n[Device]\n VendCode = 1;\n";
        assert_eq!(detect("drive.EDS", eds.as_bytes()), DocKind::Eds);
        let nodeset = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<!-- generated -->\n<UANodeSet xmlns=\"http://opcfoundation.org/UA/2011/03/UANodeSet.xsd\">";
        assert_eq!(detect("model.xml", nodeset.as_bytes()), DocKind::NodeSet);
        let gsdml = "<?xml version=\"1.0\"?><ISO15745Profile xmlns=\"x\"><ProfileHeader/>";
        assert_eq!(
            detect("GSDML-V2.4-acme.xml", gsdml.as_bytes()),
            DocKind::Gsdml
        );
        let other = "<?xml version=\"1.0\"?><project/>";
        assert_eq!(detect("plc.xml", other.as_bytes()), DocKind::Unknown);
        let ede = "#Engineering-Data-Exchange - B.I.G.-EU\nPROJECT_NAME;Demo\n";
        assert_eq!(detect("ahu.csv", ede.as_bytes()), DocKind::Ede);
        let csv = "Address,Name,Type\n40001,Voltage,FLOAT32\n40003,Current,FLOAT32\n";
        assert_eq!(detect("regs.csv", csv.as_bytes()), DocKind::Csv);
        assert_eq!(detect("notes.md", csv.as_bytes()), DocKind::Unknown);
    }

    #[test]
    fn binary_formats() {
        assert_eq!(detect("manual.bin", b"%PDF-1.7\n..."), DocKind::Pdf);
        assert_eq!(detect("photo", b"\x89PNG\r\n\x1a\n...."), DocKind::Image);
        assert_eq!(
            detect("photo.jpg", &[0xFF, 0xD8, 0xFF, 0xE0]),
            DocKind::Image
        );
        assert_eq!(detect("map.xlsx", b"PK\x03\x04...."), DocKind::Spreadsheet);
        assert_eq!(detect("archive.zip", b"PK\x03\x04...."), DocKind::Unknown);
    }

    #[test]
    fn encodings() {
        // UTF-16 LE with a byte order mark, as some EDS editors save.
        let mut bytes = vec![0xFF, 0xFE];
        for unit in "[File]\r\n[Device]\r\n".encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        assert_eq!(detect("x.eds", &bytes), DocKind::Eds);
        // Windows-1252: "°C" with a 0xB0 degree sign and a 0x96 dash.
        assert_eq!(decode_text(b"\xb0C \x96 ok"), "°C – ok");
        // A sniff that cuts a UTF-8 character keeps what came before.
        let cut = &"Temperatur °C".as_bytes()[..12];
        assert_eq!(decode_text(cut), "Temperatur ");
    }

    #[test]
    fn kinds_are_classified_once() {
        for kind in [
            DocKind::Dbc,
            DocKind::Eds,
            DocKind::NodeSet,
            DocKind::Ede,
            DocKind::Gsdml,
            DocKind::Csv,
            DocKind::Spreadsheet,
            DocKind::Pdf,
            DocKind::Image,
        ] {
            let classes = [kind.is_structured(), kind.is_table(), kind.needs_model()];
            assert_eq!(classes.iter().filter(|&&yes| yes).count(), 1, "{kind:?}");
        }
    }
}
