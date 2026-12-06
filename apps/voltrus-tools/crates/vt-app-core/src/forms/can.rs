//! CAN client and simulator forms.

use vt_protocol::{CanAdapter, CanClientSpec, CanDbc, CanSimulatorSpec};

use super::{Field, FormError, error, name, number};

/// Which kind of adapter a client opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CanAdapterKind {
    Slcan,
    GsUsb,
    Socketcan,
    Virtual,
}

impl CanAdapterKind {
    /// The kinds this computer can open: SocketCAN is Linux only.
    pub fn available() -> Vec<Self> {
        let mut kinds = vec![Self::Slcan, Self::GsUsb];
        if cfg!(target_os = "linux") {
            kinds.push(Self::Socketcan);
        }
        kinds.push(Self::Virtual);
        kinds
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Slcan => "SLCAN",
            Self::GsUsb => "gs_usb",
            Self::Socketcan => "SocketCAN",
            Self::Virtual => "Virtual bus",
        }
    }

    pub fn has_bitrate(self) -> bool {
        matches!(self, Self::Slcan | Self::GsUsb)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanClientForm {
    pub name: String,
    pub kind: CanAdapterKind,
    /// SLCAN: the serial port and its line speed.
    pub port: String,
    pub serial_baud: String,
    /// gs_usb: the adapter's serial number (empty: the first one) and the
    /// channel, from 1.
    pub device: String,
    pub channel: String,
    /// SocketCAN: the interface.
    pub ifname: String,
    /// Virtual: the bus's name.
    pub bus: String,
    pub bitrate: u32,
    pub data_bitrate: Option<u32>,
    pub listen_only: bool,
    pub dbc: CanDbc,
}

impl CanClientForm {
    pub fn from_spec(name: &str, spec: &CanClientSpec) -> Self {
        let defaults = CanClientSpec::default();
        let mut form = Self {
            name: name.to_owned(),
            kind: CanAdapterKind::Slcan,
            port: String::new(),
            serial_baud: "115200".into(),
            device: String::new(),
            channel: "1".into(),
            ifname: "can0".into(),
            bus: vt_protocol::CAN_VIRTUAL_BUS.into(),
            bitrate: spec.bitrate,
            data_bitrate: spec.data_bitrate,
            listen_only: spec.listen_only,
            dbc: spec.dbc.clone(),
        };
        if form.bitrate == 0 {
            form.bitrate = defaults.bitrate;
        }
        match &spec.adapter {
            CanAdapter::Slcan { port, serial_baud } => {
                form.kind = CanAdapterKind::Slcan;
                form.port.clone_from(port);
                form.serial_baud = serial_baud.to_string();
            }
            CanAdapter::GsUsb { device, channel } => {
                form.kind = CanAdapterKind::GsUsb;
                form.device.clone_from(device);
                form.channel = (u16::from(*channel) + 1).to_string();
            }
            CanAdapter::Socketcan { ifname } => {
                form.kind = CanAdapterKind::Socketcan;
                form.ifname.clone_from(ifname);
            }
            CanAdapter::Virtual { bus } => {
                form.kind = CanAdapterKind::Virtual;
                form.bus.clone_from(bus);
            }
        }
        form
    }

    /// The adapter the fields describe.
    fn adapter(&self) -> Result<CanAdapter, FormError> {
        adapter(
            self.kind,
            &self.port,
            &self.serial_baud,
            &self.device,
            &self.channel,
            &self.ifname,
            &self.bus,
        )
    }

    pub fn build(&self) -> Result<(String, CanClientSpec), FormError> {
        let name = name(&self.name)?;
        let adapter = self.adapter()?;
        check_rates(self.bitrate, self.data_bitrate)?;
        let rates = adapter.has_bitrate();
        Ok((
            name,
            CanClientSpec {
                adapter,
                bitrate: self.bitrate,
                data_bitrate: self.data_bitrate.filter(|_| rates),
                listen_only: self.listen_only,
                dbc: self.dbc.clone(),
            },
        ))
    }
}

/// The adapter of `kind` from the form's text fields.
fn adapter(
    kind: CanAdapterKind,
    port: &str,
    serial_baud: &str,
    device: &str,
    channel: &str,
    ifname: &str,
    bus: &str,
) -> Result<CanAdapter, FormError> {
    Ok(match kind {
        CanAdapterKind::Slcan => {
            let port = port.trim();
            if port.is_empty() {
                return Err(error(
                    Field::SerialPort,
                    "Pick the SLCAN adapter's serial port",
                ));
            }
            CanAdapter::Slcan {
                port: port.to_owned(),
                serial_baud: number(serial_baud, Field::Baud, "Serial speed", 300, 12_000_000)?,
            }
        }
        CanAdapterKind::GsUsb => {
            let channel: u8 = number(channel, Field::CanChannel, "Channel", 1, 3)?;
            CanAdapter::GsUsb {
                device: device.trim().to_owned(),
                channel: channel - 1,
            }
        }
        CanAdapterKind::Socketcan => {
            let ifname = ifname.trim();
            if ifname.is_empty() || ifname.len() > 15 || ifname.contains(['/', ' ']) {
                return Err(error(
                    Field::CanInterface,
                    "Enter a SocketCAN interface, like can0 or vcan0",
                ));
            }
            CanAdapter::Socketcan {
                ifname: ifname.to_owned(),
            }
        }
        CanAdapterKind::Virtual => CanAdapter::Virtual {
            bus: bus_name(bus)?,
        },
    })
}

/// A CAN FD data rate must be faster than the nominal one.
fn check_rates(bitrate: u32, data_bitrate: Option<u32>) -> Result<(), FormError> {
    match data_bitrate {
        Some(data) if data <= bitrate => Err(error(
            Field::CanBitrate,
            "The CAN FD data rate must be faster than the nominal bit rate",
        )),
        _ => Ok(()),
    }
}

/// A virtual bus's name: short, without spaces.
fn bus_name(text: &str) -> Result<String, FormError> {
    let bus = text.trim();
    if bus.is_empty() || bus.len() > 32 || bus.contains(char::is_whitespace) {
        return Err(error(
            Field::CanBus,
            "Name the virtual bus in one word, like vbus0",
        ));
    }
    Ok(bus.to_owned())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanSimulatorForm {
    pub name: String,
    /// Where it plays: a virtual bus in this app, or a real adapter.
    pub kind: CanAdapterKind,
    /// Virtual: the bus's name.
    pub bus: String,
    /// The adapter's fields, as a client's.
    pub port: String,
    pub serial_baud: String,
    pub device: String,
    pub channel: String,
    pub ifname: String,
    pub bitrate: u32,
    pub data_bitrate: Option<u32>,
    pub fd: bool,
}

impl CanSimulatorForm {
    pub fn from_spec(name: &str, spec: &CanSimulatorSpec) -> Self {
        // The adapter's fields read as a client's would on the same adapter.
        let adapter = CanClientForm::from_spec(
            name,
            &CanClientSpec {
                adapter: spec.hardware().cloned().unwrap_or(CanAdapter::Virtual {
                    bus: spec.bus.clone(),
                }),
                bitrate: spec.bitrate,
                data_bitrate: spec.data_bitrate,
                ..CanClientSpec::default()
            },
        );
        Self {
            name: name.to_owned(),
            kind: adapter.kind,
            bus: spec.bus.clone(),
            port: adapter.port,
            serial_baud: adapter.serial_baud,
            device: adapter.device,
            channel: adapter.channel,
            ifname: adapter.ifname,
            bitrate: adapter.bitrate,
            data_bitrate: adapter.data_bitrate,
            fd: spec.fd,
        }
    }

    pub fn build(&self) -> Result<(String, CanSimulatorSpec), FormError> {
        let name = name(&self.name)?;
        let defaults = CanSimulatorSpec::default();
        let (bus, adapter) = match self.kind {
            CanAdapterKind::Virtual => (bus_name(&self.bus)?, None),
            kind => (
                // Kept for switching back; a bad name is not this form's problem now.
                bus_name(&self.bus).unwrap_or(defaults.bus),
                Some(adapter(
                    kind,
                    &self.port,
                    &self.serial_baud,
                    &self.device,
                    &self.channel,
                    &self.ifname,
                    &self.bus,
                )?),
            ),
        };
        let rates = adapter.as_ref().is_some_and(CanAdapter::has_bitrate);
        if rates {
            check_rates(self.bitrate, self.data_bitrate)?;
        }
        Ok((
            name,
            CanSimulatorSpec {
                bus,
                fd: self.fd,
                adapter,
                bitrate: self.bitrate,
                data_bitrate: self.data_bitrate.filter(|_| rates),
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_specs_survive_their_forms() {
        let client = CanSimulatorSpec::default().client();
        let form = CanClientForm::from_spec("Bus", &client);
        assert_eq!(form.kind, CanAdapterKind::Virtual);
        assert_eq!(form.build().expect("valid").1, client);
        let gs_usb = CanClientSpec {
            adapter: CanAdapter::GsUsb {
                device: "0039001A".into(),
                channel: 1,
            },
            data_bitrate: Some(2_000_000),
            ..CanClientSpec::default()
        };
        let form = CanClientForm::from_spec("Bus", &gs_usb);
        assert_eq!(form.channel, "2");
        assert_eq!(form.build().expect("valid").1, gs_usb);
        let simulator = CanSimulatorSpec::default();
        let form = CanSimulatorForm::from_spec("Genset", &simulator);
        assert_eq!(form.build().expect("valid").1, simulator);
    }

    #[test]
    fn a_client_form_names_the_field_that_is_wrong() {
        let mut form = CanClientForm::from_spec("Bus", &CanClientSpec::default());
        assert_eq!(form.build().expect_err("no port").field, Field::SerialPort);
        form.port = "/dev/cu.usbmodem1".into();
        form.data_bitrate = Some(250_000);
        assert_eq!(form.build().expect_err("slow FD").field, Field::CanBitrate);
        form.data_bitrate = Some(2_000_000);
        assert!(form.build().is_ok());
        form.kind = CanAdapterKind::GsUsb;
        form.channel = "0".into();
        assert_eq!(form.build().expect_err("channel").field, Field::CanChannel);
        form.kind = CanAdapterKind::Socketcan;
        form.ifname = " ".into();
        assert_eq!(
            form.build().expect_err("interface").field,
            Field::CanInterface
        );
        form.kind = CanAdapterKind::Virtual;
        form.bus = "two words".into();
        assert_eq!(form.build().expect_err("bus").field, Field::CanBus);
        // A virtual bus has no bit rate, so no CAN FD data rate either.
        form.bus = "vbus1".into();
        assert_eq!(form.build().expect("valid").1.data_bitrate, None);
    }

    #[test]
    fn a_simulator_plays_on_a_virtual_bus_or_an_adapter() {
        let mut form = CanSimulatorForm::from_spec("Genset", &CanSimulatorSpec::default());
        assert_eq!(form.kind, CanAdapterKind::Virtual);
        form.kind = CanAdapterKind::Slcan;
        assert_eq!(form.build().expect_err("no port").field, Field::SerialPort);
        form.port = "/dev/ttyACM0".into();
        form.bitrate = 250_000;
        form.data_bitrate = Some(2_000_000);
        let (_, spec) = form.build().expect("on an SLCAN adapter");
        assert_eq!(
            spec.adapter,
            Some(CanAdapter::Slcan {
                port: "/dev/ttyACM0".into(),
                serial_baud: 115_200
            })
        );
        assert_eq!(
            (spec.bitrate, spec.data_bitrate),
            (250_000, Some(2_000_000))
        );
        assert_eq!(
            spec.bus,
            vt_protocol::CAN_VIRTUAL_BUS,
            "kept for switching back"
        );
        // It opens again the way it was saved.
        assert_eq!(
            CanSimulatorForm::from_spec("Genset", &spec)
                .build()
                .expect("valid")
                .1,
            spec
        );
        form.data_bitrate = Some(125_000);
        assert_eq!(form.build().expect_err("slow FD").field, Field::CanBitrate);
        // SocketCAN's rate is the interface's: none in the spec.
        form.kind = CanAdapterKind::Socketcan;
        form.ifname = "vcan0".into();
        let (_, spec) = form.build().expect("on vcan0");
        assert_eq!(spec.data_bitrate, None);
        form.kind = CanAdapterKind::Virtual;
        form.bus = "two words".into();
        assert_eq!(form.build().expect_err("bus").field, Field::CanBus);
    }

    #[test]
    fn socketcan_is_offered_only_on_linux() {
        assert_eq!(
            CanAdapterKind::available().contains(&CanAdapterKind::Socketcan),
            cfg!(target_os = "linux")
        );
    }

    #[test]
    fn slcan_comes_first_and_is_the_default() {
        // SLCAN needs no driver on any OS (gs_usb needs WinUSB on Windows).
        assert_eq!(
            CanAdapterKind::available().first(),
            Some(&CanAdapterKind::Slcan)
        );
        assert!(matches!(
            CanClientSpec::default().adapter,
            CanAdapter::Slcan { .. }
        ));
    }
}
