//! ASCII DXF: block references and their attributes (INSERT + ATTRIB … SEQEND), which is where
//! AutoCAD Electrical keeps its data. Geometry, layers and styles are skipped.

/// One block reference with its attributes.
#[derive(Debug, Clone, Default)]
pub struct Insert {
    /// Block name, upper case.
    pub block: String,
    pub handle: String,
    /// "" for model space, else the layout or block it is on.
    pub owner: String,
    /// Attribute tag (upper case) → value, in the order they were found.
    pub attrs: Vec<(String, String)>,
}

impl Insert {
    pub fn attr(&self, tag: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(t, _)| t == tag)
            .map(|(_, v)| v.as_str())
    }

    fn set(&mut self, tag: String, value: String) {
        match self.attrs.iter_mut().find(|(t, _)| *t == tag) {
            Some(slot) => slot.1 = value,
            None => self.attrs.push((tag, value)),
        }
    }
}

pub struct Doc {
    pub inserts: Vec<Insert>,
}

pub fn is_binary_dxf(head: &[u8]) -> bool {
    head.starts_with(b"AutoCAD Binary DXF")
}

/// `\U+00E9` escapes (DXF before 2007) and `%%c`/`%%d`/`%%p` control codes → text.
fn dxf_text(s: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\\'
            && chars.get(i + 1).is_some_and(|c| *c == 'U')
            && chars.get(i + 2) == Some(&'+')
            && i + 7 <= chars.len()
        {
            let hex: String = chars[i + 3..i + 7].iter().collect();
            if hex.chars().all(|c| c.is_ascii_hexdigit())
                && let Some(c) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32)
            {
                out.push(c);
                i += 7;
                continue;
            }
        }
        if chars[i] == '%' && chars.get(i + 1) == Some(&'%') {
            match chars.get(i + 2).map(char::to_ascii_lowercase) {
                Some('c') => {
                    out.push('Ø');
                    i += 3;
                    continue;
                }
                Some('d') => {
                    out.push('°');
                    i += 3;
                    continue;
                }
                Some('p') => {
                    out.push('±');
                    i += 3;
                    continue;
                }
                Some('u' | 'o') => {
                    i += 3;
                    continue;
                }
                Some('%') => {
                    out.push('%');
                    i += 3;
                    continue;
                }
                _ => {}
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Every INSERT of an ASCII DXF with its attributes.
pub fn read_dxf(text: &str) -> Result<Doc, String> {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() < 4 || lines[0].trim() != "0" {
        return Err("Not an ASCII DXF file (it must start with a 0 group)".into());
    }
    let mut inserts = Vec::new();
    let mut section = String::new();
    let mut block_name = String::new();
    let mut current: Option<Insert> = None;
    let mut in_attrib = false;
    let mut attr_tag = String::new();
    let mut attr_value = String::new();
    let mut attr_parts: Vec<String> = Vec::new();
    let mut attr_constant = false;
    let mut entity = String::new();

    fn end_attrib(
        current: &mut Option<Insert>,
        in_attrib: &mut bool,
        tag: &mut String,
        value: &mut String,
        parts: &mut Vec<String>,
        constant: &mut bool,
    ) {
        if let Some(insert) = current.as_mut()
            && *in_attrib
            && !tag.is_empty()
            && !*constant
        {
            let text = dxf_text(&format!("{}{}", parts.join(""), value));
            insert.set(tag.to_uppercase(), text.trim().to_owned());
        }
        *in_attrib = false;
        tag.clear();
        value.clear();
        parts.clear();
        *constant = false;
    }

    let n = lines.len() - 1;
    let mut i = 0;
    while i < n {
        let code: i64 = lines[i]
            .trim()
            .parse()
            .map_err(|_| format!("Bad group code on line {}", i + 1))?;
        let value = lines[i + 1];
        let v = value.trim();
        i += 2;
        if code == 0 {
            if in_attrib {
                end_attrib(
                    &mut current,
                    &mut in_attrib,
                    &mut attr_tag,
                    &mut attr_value,
                    &mut attr_parts,
                    &mut attr_constant,
                );
            }
            if v == "ATTRIB" && current.is_some() {
                in_attrib = true;
                entity = "ATTRIB".into();
                continue;
            }
            if let Some(insert) = current.take()
                && !insert.attrs.is_empty()
            {
                inserts.push(insert);
            }
            entity = v.to_owned();
            match v {
                "SECTION" => section = "?".into(),
                "ENDSEC" => section.clear(),
                "BLOCK" | "ENDBLK" => block_name.clear(),
                "INSERT" if section == "ENTITIES" || section == "BLOCKS" => {
                    current = Some(Insert {
                        owner: if section == "BLOCKS" {
                            block_name.clone()
                        } else {
                            String::new()
                        },
                        ..Insert::default()
                    });
                }
                _ => {}
            }
            continue;
        }
        if section == "?" && code == 2 {
            section = v.to_owned();
            continue;
        }
        if section == "HEADER" {
            continue;
        }
        if section == "BLOCKS" && entity == "BLOCK" && code == 2 {
            block_name = v.to_owned();
        }
        if in_attrib {
            match code {
                2 => attr_tag = v.to_owned(),
                1 => attr_value = value.to_owned(),
                3 => attr_parts.push(value.to_owned()),
                70 => attr_constant = v.parse::<i64>().unwrap_or(0) & 2 != 0,
                _ => {}
            }
            continue;
        }
        if let Some(insert) = current.as_mut()
            && entity == "INSERT"
        {
            match code {
                2 => insert.block = v.to_uppercase(),
                5 => insert.handle = v.to_owned(),
                410 => insert.owner = v.to_owned(),
                _ => {}
            }
        }
    }
    end_attrib(
        &mut current,
        &mut in_attrib,
        &mut attr_tag,
        &mut attr_value,
        &mut attr_parts,
        &mut attr_constant,
    );
    if let Some(insert) = current.take()
        && !insert.attrs.is_empty()
    {
        inserts.push(insert);
    }
    Ok(Doc { inserts })
}
