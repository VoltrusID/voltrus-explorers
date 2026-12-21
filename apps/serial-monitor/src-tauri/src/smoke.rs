//! `Serial Monitor --smoke [file]`: the app's own headless self-test (run by `mt_store::smoke`, see there).
//!
//! Lists the serial ports (SetupAPI on Windows, IOKit on macOS) and checks the hex and text send encodings. CI
//! machines have no serial port, so no port is opened.

pub async fn selftest() -> Result<String, String> {
    let ports = mt_serial::list_ports().map_err(|e| format!("serial enumeration: {e}"))?;
    let hex = crate::decode_payload("01 03 00 00 00 0A C5 CD", "hex")?;
    if hex != [0x01, 0x03, 0x00, 0x00, 0x00, 0x0A, 0xC5, 0xCD] {
        return Err(format!("hex payload decoded as {hex:02X?}"));
    }
    let text = crate::decode_payload("AT", "text")?;
    if text != b"AT" {
        return Err(format!("text payload decoded as {text:02X?}"));
    }
    let names: Vec<&str> = ports.iter().map(|p| p.port_name.as_str()).take(5).collect();
    Ok(format!("{} serial ports ({}), hex and text payloads encode", ports.len(), if names.is_empty() { "none".to_string() } else { names.join(", ") }))
}
