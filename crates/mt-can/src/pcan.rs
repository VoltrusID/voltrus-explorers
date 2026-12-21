//! PEAK-System PCAN adapters (PCAN-USB, PCAN-USB Pro, PCAN-PCI ...) on Windows, through PEAK's PCAN-Basic API.
//! Beta: written against PCANBasic.h and unit-tested, not yet run against a real PEAK adapter.
//!
//! `PCANBasic.dll` is not shipped with the app: PEAK's driver setup (or the free PCAN-Basic package) installs it in
//! `System32`, and the app loads it at runtime when a PCAN connection is opened or the channels are listed. Without it
//! the app says to install the PEAK driver. Classic CAN only (CAN FD on PCAN needs `CAN_InitializeFD`, not done yet).
//!
//! Receiving polls `CAN_Read` every millisecond until the queue is empty; the controller state comes from
//! `CAN_GetStatus` four times a second. PCAN does not report error counters, so the status has none.

use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;

use crate::bus::{BusEvent, CanHandle};
use crate::error::CanError;
use crate::frame::{BusState, BusStatus, CanFrame, Direction, TimedFrame, now_us};

// ---- PCAN-Basic constants (PCANBasic.h) ------------------------------------------------------------------------

const PCAN_ERROR_OK: u32 = 0x00000;
const PCAN_ERROR_XMTFULL: u32 = 0x00001;
const PCAN_ERROR_OVERRUN: u32 = 0x00002;
const PCAN_ERROR_BUSLIGHT: u32 = 0x00004;
const PCAN_ERROR_BUSHEAVY: u32 = 0x00008;
const PCAN_ERROR_BUSOFF: u32 = 0x00010;
const PCAN_ERROR_QRCVEMPTY: u32 = 0x00020;
const PCAN_ERROR_QOVERRUN: u32 = 0x00040;
const PCAN_ERROR_BUSPASSIVE: u32 = 0x40000;
const PCAN_ERROR_ANYBUSERR: u32 = PCAN_ERROR_BUSLIGHT | PCAN_ERROR_BUSHEAVY | PCAN_ERROR_BUSOFF | PCAN_ERROR_BUSPASSIVE;

const PCAN_CHANNEL_CONDITION: u8 = 0x0D;
const PCAN_LISTEN_ONLY: u8 = 0x08;
const PCAN_PARAMETER_ON: u32 = 0x01;
const PCAN_CHANNEL_AVAILABLE: u32 = 0x01;
const PCAN_CHANNEL_OCCUPIED: u32 = 0x02;

const MSGTYPE_STANDARD: u8 = 0x00;
const MSGTYPE_RTR: u8 = 0x01;
const MSGTYPE_EXTENDED: u8 = 0x02;
/// FD, BRS, ESI, echo, error and status messages: not classic frames this driver passes on.
const MSGTYPE_NOT_CLASSIC: u8 = 0x04 | 0x08 | 0x10 | 0x20 | 0x40 | 0x80;

/// English, for `CAN_GetErrorText`.
const LANGUAGE_ENGLISH: u16 = 0x09;

/// Channel handles the app looks at: PCAN-USB 1-16, then PCAN-PCI 1-8.
const CHANNELS: &[(u16, &str)] = &[
    (0x51, "PCAN-USB 1"), (0x52, "PCAN-USB 2"), (0x53, "PCAN-USB 3"), (0x54, "PCAN-USB 4"),
    (0x55, "PCAN-USB 5"), (0x56, "PCAN-USB 6"), (0x57, "PCAN-USB 7"), (0x58, "PCAN-USB 8"),
    (0x509, "PCAN-USB 9"), (0x50A, "PCAN-USB 10"), (0x50B, "PCAN-USB 11"), (0x50C, "PCAN-USB 12"),
    (0x50D, "PCAN-USB 13"), (0x50E, "PCAN-USB 14"), (0x50F, "PCAN-USB 15"), (0x510, "PCAN-USB 16"),
    (0x41, "PCAN-PCI 1"), (0x42, "PCAN-PCI 2"), (0x43, "PCAN-PCI 3"), (0x44, "PCAN-PCI 4"),
    (0x45, "PCAN-PCI 5"), (0x46, "PCAN-PCI 6"), (0x47, "PCAN-PCI 7"), (0x48, "PCAN-PCI 8"),
];

/// `TPCANBaudrate` (BTR0/BTR1) for the classic bit rates PCAN-Basic predefines.
pub fn btr0btr1(bitrate: u32) -> Option<u16> {
    Some(match bitrate {
        1_000_000 => 0x0014,
        800_000 => 0x0016,
        500_000 => 0x001C,
        250_000 => 0x011C,
        125_000 => 0x031C,
        100_000 => 0x432F,
        95_000..=95_300 => 0xC34E,
        83_000..=83_400 => 0x852B,
        50_000 => 0x472F,
        47_000..=47_700 => 0x1414,
        33_000..=33_400 => 0x8B2F,
        20_000 => 0x532F,
        10_000 => 0x672F,
        5_000 => 0x7F7F,
        _ => return None,
    })
}

/// The bit rates [`btr0btr1`] knows, in bit/s.
pub const BITRATES: &[u32] = &[10_000, 20_000, 50_000, 83_333, 100_000, 125_000, 250_000, 500_000, 800_000, 1_000_000];

#[repr(C)]
#[derive(Default)]
struct TpcanMsg {
    id: u32,
    msgtype: u8,
    len: u8,
    data: [u8; 8],
}

#[repr(C)]
#[derive(Default)]
struct TpcanTimestamp {
    millis: u32,
    millis_overflow: u16,
    micros: u16,
}

type FnInitialize = unsafe extern "system" fn(u16, u16, u8, u32, u16) -> u32;
type FnUninitialize = unsafe extern "system" fn(u16) -> u32;
type FnRead = unsafe extern "system" fn(u16, *mut TpcanMsg, *mut TpcanTimestamp) -> u32;
type FnWrite = unsafe extern "system" fn(u16, *mut TpcanMsg) -> u32;
type FnGetStatus = unsafe extern "system" fn(u16) -> u32;
type FnGetValue = unsafe extern "system" fn(u16, u8, *mut std::ffi::c_void, u32) -> u32;
type FnSetValue = unsafe extern "system" fn(u16, u8, *mut std::ffi::c_void, u32) -> u32;
type FnGetErrorText = unsafe extern "system" fn(u32, u16, *mut std::ffi::c_char) -> u32;

/// The functions of a loaded `PCANBasic.dll`. The library stays loaded while this lives.
struct Api {
    initialize: FnInitialize,
    uninitialize: FnUninitialize,
    read: FnRead,
    write: FnWrite,
    get_status: FnGetStatus,
    get_value: FnGetValue,
    set_value: FnSetValue,
    get_error_text: FnGetErrorText,
    _lib: libloading::Library,
}

const NOT_INSTALLED: &str = "PCAN adapters need PEAK's driver: install the PEAK-System driver package (it includes PCANBasic.dll) from https://www.peak-system.com/Drivers.523.0.html, then connect again.";

impl Api {
    fn load() -> Result<Arc<Api>, CanError> {
        if !cfg!(windows) {
            return Err(CanError::Unsupported("PCAN adapters are supported on Windows. On this computer, use an SLCAN or gs_usb adapter.".into()));
        }
        // SAFETY: PCANBasic.dll is PEAK's library; loading it runs no code of ours.
        let lib = unsafe { libloading::Library::new("PCANBasic.dll") }.map_err(|_| CanError::Adapter(NOT_INSTALLED.into()))?;
        // SAFETY: the signatures match PCANBasic.h (all functions are WINAPI, the system ABI).
        unsafe {
            let get = |name: &[u8]| -> Result<*const (), CanError> {
                lib.get::<*const ()>(name)
                    .map(|s| *s)
                    .map_err(|_| CanError::Adapter(format!("PCANBasic.dll has no {} (update the PEAK driver)", String::from_utf8_lossy(&name[..name.len() - 1]))))
            };
            Ok(Arc::new(Api {
                initialize: std::mem::transmute::<*const (), FnInitialize>(get(b"CAN_Initialize\0")?),
                uninitialize: std::mem::transmute::<*const (), FnUninitialize>(get(b"CAN_Uninitialize\0")?),
                read: std::mem::transmute::<*const (), FnRead>(get(b"CAN_Read\0")?),
                write: std::mem::transmute::<*const (), FnWrite>(get(b"CAN_Write\0")?),
                get_status: std::mem::transmute::<*const (), FnGetStatus>(get(b"CAN_GetStatus\0")?),
                get_value: std::mem::transmute::<*const (), FnGetValue>(get(b"CAN_GetValue\0")?),
                set_value: std::mem::transmute::<*const (), FnSetValue>(get(b"CAN_SetValue\0")?),
                get_error_text: std::mem::transmute::<*const (), FnGetErrorText>(get(b"CAN_GetErrorText\0")?),
                _lib: lib,
            }))
        }
    }

    fn error_text(&self, code: u32) -> String {
        let mut buf = [0 as std::ffi::c_char; 256];
        // SAFETY: the buffer is the 256 bytes the API asks for.
        let r = unsafe { (self.get_error_text)(code, LANGUAGE_ENGLISH, buf.as_mut_ptr()) };
        if r != PCAN_ERROR_OK {
            return format!("PCAN error 0x{code:X}");
        }
        // SAFETY: the API wrote a NUL-terminated string into the buffer.
        unsafe { std::ffi::CStr::from_ptr(buf.as_ptr()) }.to_string_lossy().into_owned()
    }

    fn condition(&self, channel: u16) -> Option<u32> {
        let mut v: u32 = 0;
        // SAFETY: a 4-byte buffer for a DWORD parameter.
        let r = unsafe { (self.get_value)(channel, PCAN_CHANNEL_CONDITION, (&mut v as *mut u32).cast(), 4) };
        (r == PCAN_ERROR_OK).then_some(v)
    }
}

/// A PCAN channel found by [`list_channels`].
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PcanChannel {
    /// PCAN-Basic channel handle, e.g. 0x51 for PCAN-USB 1.
    pub handle: u16,
    pub name: String,
    /// Another program has it open (PCAN-View, for example).
    pub occupied: bool,
}

/// The PCAN channels that are plugged in. Fails with a message saying what to install when PCANBasic.dll is missing.
pub fn list_channels() -> Result<Vec<PcanChannel>, CanError> {
    let api = Api::load()?;
    Ok(CHANNELS
        .iter()
        .filter_map(|&(handle, name)| {
            let c = api.condition(handle)?;
            (c & (PCAN_CHANNEL_AVAILABLE | PCAN_CHANNEL_OCCUPIED) != 0).then(|| PcanChannel {
                handle,
                name: name.to_string(),
                occupied: c & PCAN_CHANNEL_AVAILABLE == 0,
            })
        })
        .collect())
}

/// The name of a channel handle, e.g. "PCAN-USB 1".
pub fn channel_name(handle: u16) -> String {
    CHANNELS.iter().find(|c| c.0 == handle).map(|c| c.1.to_string()).unwrap_or_else(|| format!("PCAN channel 0x{handle:X}"))
}

fn state_of(status: u32) -> BusState {
    if status & PCAN_ERROR_BUSOFF != 0 {
        BusState::BusOff
    } else if status & PCAN_ERROR_BUSPASSIVE != 0 {
        BusState::ErrorPassive
    } else if status & (PCAN_ERROR_BUSHEAVY | PCAN_ERROR_BUSLIGHT) != 0 {
        BusState::ErrorWarning
    } else {
        BusState::ErrorActive
    }
}

fn frame_of(msg: &TpcanMsg) -> Option<CanFrame> {
    if msg.msgtype & MSGTYPE_NOT_CLASSIC != 0 {
        return None;
    }
    let extended = msg.msgtype & MSGTYPE_EXTENDED != 0;
    let len = msg.len.min(8);
    if msg.msgtype & MSGTYPE_RTR != 0 {
        CanFrame::remote(msg.id, extended, len).ok()
    } else {
        CanFrame::with_ext(msg.id, extended, &msg.data[..len as usize]).ok()
    }
}

fn msg_of(frame: &CanFrame) -> Result<TpcanMsg, CanError> {
    if frame.fd {
        return Err(CanError::Unsupported("PCAN connections are classic CAN in this version; send a classic frame.".into()));
    }
    let mut msg = TpcanMsg { id: frame.id, ..Default::default() };
    msg.msgtype = if frame.extended { MSGTYPE_EXTENDED } else { MSGTYPE_STANDARD };
    if frame.rtr {
        msg.msgtype |= MSGTYPE_RTR;
        msg.len = frame.rtr_len.min(8);
    } else {
        msg.len = frame.data.len().min(8) as u8;
        msg.data[..msg.len as usize].copy_from_slice(&frame.data[..msg.len as usize]);
    }
    Ok(msg)
}

/// Opens a PCAN channel at a classic bit rate.
pub async fn open(handle: u16, bitrate: u32, listen_only: bool, description: String) -> Result<CanHandle, CanError> {
    let btr = btr0btr1(bitrate).ok_or_else(|| {
        CanError::Unsupported(format!("PCAN has no preset for {}; pick one of the listed bit rates.", crate::bus::rate_text(bitrate)))
    })?;
    let api = Api::load()?;
    if listen_only {
        let mut on = PCAN_PARAMETER_ON;
        // SAFETY: a 4-byte buffer for a DWORD parameter. Set before CAN_Initialize, as PEAK documents.
        let r = unsafe { (api.set_value)(handle, PCAN_LISTEN_ONLY, (&mut on as *mut u32).cast(), 4) };
        if r != PCAN_ERROR_OK {
            return Err(CanError::Adapter(format!("{}: listen-only mode: {}", channel_name(handle), api.error_text(r))));
        }
    }
    // SAFETY: plain values; HwType, IOPort and Interrupt are only used by non-plug-and-play hardware.
    let r = unsafe { (api.initialize)(handle, btr, 0, 0, 0) };
    if r != PCAN_ERROR_OK {
        return Err(CanError::Adapter(format!(
            "cannot open {}: {} (is it plugged in, and not open in PCAN-View or another program?)",
            channel_name(handle),
            api.error_text(r)
        )));
    }

    let (mut d, make) = crate::bus::channels(description, false);
    let _ = d.events.send(BusEvent::Info(format!(
        "{} at {} through PEAK PCAN-Basic{}",
        channel_name(handle),
        crate::bus::rate_text(bitrate),
        if listen_only { ", listen only" } else { "" }
    )));
    let task = tokio::spawn(async move {
        let mut poll = tokio::time::interval(Duration::from_millis(1));
        poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut status_tick = tokio::time::interval(Duration::from_millis(250));
        let mut status = BusStatus::default();
        let reason = loop {
            tokio::select! {
                _ = &mut d.stop => break None,
                req = d.requests.recv() => match req {
                    None => break None,
                    Some((frame, done)) => {
                        if listen_only {
                            let _ = done.send(Err(CanError::Unsupported("the channel is open in listen-only mode".into())));
                            continue;
                        }
                        let result = msg_of(&frame).and_then(|mut msg| {
                            // SAFETY: a valid TPCANMsg.
                            let r = unsafe { (api.write)(handle, &mut msg) };
                            if r == PCAN_ERROR_OK {
                                Ok(())
                            } else if r & PCAN_ERROR_XMTFULL != 0 {
                                Err(CanError::Adapter(format!("the PCAN transmit queue is full: {}", crate::frame::NO_ACK_HINT)))
                            } else {
                                Err(CanError::Adapter(api.error_text(r)))
                            }
                        });
                        if result.is_ok() {
                            let _ = d.events.send(BusEvent::Frame(TimedFrame { ts_us: now_us(), dir: Direction::Tx, frame }));
                        }
                        let _ = done.send(result);
                    }
                },
                _ = poll.tick() => {
                    // Drain what has arrived; a bounded batch keeps sends and stop responsive.
                    for _ in 0..512 {
                        let mut msg = TpcanMsg::default();
                        let mut ts = TpcanTimestamp::default();
                        // SAFETY: valid out-pointers.
                        let r = unsafe { (api.read)(handle, &mut msg, &mut ts) };
                        if r == PCAN_ERROR_OK {
                            if let Some(frame) = frame_of(&msg) {
                                let _ = d.events.send(BusEvent::Frame(TimedFrame { ts_us: now_us(), dir: Direction::Rx, frame }));
                            }
                            continue;
                        }
                        if r & PCAN_ERROR_QRCVEMPTY != 0 {
                            break;
                        }
                        if r & (PCAN_ERROR_OVERRUN | PCAN_ERROR_QOVERRUN) != 0 {
                            let _ = d.events.send(BusEvent::Error("the PCAN receive queue overflowed; frames were lost".into()));
                        } else if r & PCAN_ERROR_ANYBUSERR == 0 {
                            let _ = d.events.send(BusEvent::Error(api.error_text(r)));
                        }
                        break;
                    }
                }
                _ = status_tick.tick() => {
                    // SAFETY: plain value.
                    let s = unsafe { (api.get_status)(handle) };
                    if s & !(PCAN_ERROR_ANYBUSERR | PCAN_ERROR_QRCVEMPTY | PCAN_ERROR_OVERRUN | PCAN_ERROR_QOVERRUN | PCAN_ERROR_XMTFULL) != 0 {
                        // Not a bus state: the adapter is gone (unplugged) or the driver failed.
                        break Some(format!("{} stopped: {}", channel_name(handle), api.error_text(s)));
                    }
                    let state = state_of(s);
                    if state != status.state {
                        status.state = state;
                        let _ = d.events.send(BusEvent::Status(status));
                    }
                }
            }
        };
        // SAFETY: plain value.
        unsafe { (api.uninitialize)(handle) };
        let _ = d.events.send(BusEvent::Closed(reason));
    });
    Ok(make(task))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn struct_layouts_match_pcanbasic_h() {
        assert_eq!(std::mem::size_of::<TpcanMsg>(), 16);
        assert_eq!(std::mem::offset_of!(TpcanMsg, msgtype), 4);
        assert_eq!(std::mem::offset_of!(TpcanMsg, data), 6);
        assert_eq!(std::mem::size_of::<TpcanTimestamp>(), 8);
    }

    #[test]
    fn every_offered_bitrate_has_a_preset() {
        for &b in BITRATES {
            assert!(btr0btr1(b).is_some(), "{b}");
        }
        assert_eq!(btr0btr1(500_000), Some(0x001C));
        assert_eq!(btr0btr1(250_000), Some(0x011C));
        assert_eq!(btr0btr1(750_000), None);
    }

    #[test]
    fn frames_round_trip_through_tpcanmsg() {
        let f = CanFrame::with_ext(0x18FEF100, true, &[1, 2, 3]).unwrap();
        let m = msg_of(&f).unwrap();
        assert_eq!((m.msgtype, m.len), (MSGTYPE_EXTENDED, 3));
        assert_eq!(frame_of(&m).unwrap(), f);
        let r = CanFrame::remote(0x123, false, 4).unwrap();
        let m = msg_of(&r).unwrap();
        assert_eq!((m.msgtype, m.len), (MSGTYPE_RTR, 4));
        assert_eq!(frame_of(&m).unwrap(), r);
        // Status and error messages are not frames.
        assert!(frame_of(&TpcanMsg { msgtype: 0x80, ..Default::default() }).is_none());
        assert!(msg_of(&CanFrame::fd(0x10, false, true, &[0; 12]).unwrap()).is_err());
    }

    #[test]
    fn status_bits_map_to_controller_states() {
        assert_eq!(state_of(0), BusState::ErrorActive);
        assert_eq!(state_of(PCAN_ERROR_BUSLIGHT), BusState::ErrorWarning);
        assert_eq!(state_of(PCAN_ERROR_BUSPASSIVE | PCAN_ERROR_BUSLIGHT), BusState::ErrorPassive);
        assert_eq!(state_of(PCAN_ERROR_BUSOFF), BusState::BusOff);
    }

    #[cfg(not(windows))]
    #[test]
    fn other_systems_are_told_it_is_windows_only() {
        assert!(list_channels().unwrap_err().to_string().contains("Windows"));
    }
}
