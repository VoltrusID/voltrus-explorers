//! `CAN Explorer --smoke [file]`: the app's own headless self-test (run by `mt_store::smoke`, see there).
//!
//! Two nodes on the in-app virtual bus (the one the simulator uses) exchange a frame, the serial ports are listed
//! (SLCAN adapters) and, on Windows, PEAK's PCANBasic.dll is looked for (CI machines have none, which is fine).

use mt_can::{BusEvent, CanFrame, VirtualBus};

pub async fn selftest() -> Result<String, String> {
    let bus = VirtualBus::new();
    let a = bus.attach();
    let mut b = bus.attach();
    let mut events = b.take_events().ok_or("no event stream")?;
    let frame = CanFrame::new(0x123, &[0xCA, 0xFE]).map_err(|e| e.to_string())?;
    a.send(frame.clone()).await.map_err(|e| format!("send: {e}"))?;
    let got = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while let Some(ev) = events.recv().await {
            if let BusEvent::Frame(f) = ev {
                return Some(f.frame);
            }
        }
        None
    })
    .await
    .map_err(|_| "the frame did not arrive within 5 s".to_string())?;
    if got.as_ref() != Some(&frame) {
        return Err(format!("received {got:?}, sent {frame:?}"));
    }
    a.close().await;
    b.close().await;

    let ports = mt_can::list_ports().map_err(|e| format!("serial enumeration: {e}"))?;
    let pcan = if cfg!(windows) {
        match mt_can::pcan::list_channels() {
            Ok(c) => format!(", PCANBasic.dll loaded ({} channels)", c.len()),
            Err(_) => ", no PCANBasic.dll (PEAK driver not installed)".to_string(),
        }
    } else {
        String::new()
    };
    Ok(format!("virtual bus frame 0x123 delivered, {} serial ports{pcan}", ports.len()))
}
