//! The connection editor sheet: text fields bound to a validated form.

use gpui::{App, AppContext as _, Context, Entity, SharedString, Subscription, Window};
use vt_app_core::ConnectionId;
use vt_app_core::forms::{BlockForm, FormError, MasterForm, SlaveForm, Transport, next_block};
use vt_protocol::{
    Area, DataType, ModbusMasterSpec, ModbusSlaveSpec, MqttBrokerSpec, MqttClientSpec, Protocol,
    Role, SessionSpec, WordOrder,
};
use vt_ui::text_input::{InputEvent, InputKind, TextInput};

use super::AppModel;
use super::bacnet::{BacnetFields, NEW_CLIENT_NAME, NEW_DEVICE_NAME};
use super::ble::BleFields;
use super::opcua::OpcuaFields;

mod dnp3;
mod mqtt;
mod serial;

pub use dnp3::{Dnp3Fields, NEW_MASTER_NAME, NEW_OUTSTATION_NAME};
pub use mqtt::MqttFields;
mod enip;

pub use enip::{EnipDiscovery, EnipFields};
pub use serial::SerialFields;
mod s7;

pub use s7::{CPU_PRESETS, NEW_S7_CLIENT_NAME, NEW_S7_SERVER_NAME, S7Fields};
mod nats;

pub use nats::NatsFields;
mod cnc;

pub use cnc::{
    CncFields, NEW_FOCAS_CLIENT_NAME, NEW_FOCAS_SIMULATOR_NAME, NEW_MTCONNECT_AGENT_NAME,
    NEW_MTCONNECT_CLIENT_NAME,
};
mod secsgem;

pub use secsgem::{NEW_SECSGEM_CLIENT_NAME, NEW_SECSGEM_SIMULATOR_NAME, SecsGemFields};
mod can;

pub use can::{CanFields, NEW_CAN_CLIENT_NAME, NEW_CAN_SIMULATOR_NAME, dbc_summary};
mod historian;

pub use historian::{HistorianFields, NEW_HISTORIAN_NAME};
mod cfx;

pub use cfx::{CfxFields, NEW_CFX_CLIENT_NAME, NEW_CFX_SIMULATOR_NAME};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorKind {
    Master,
    Slave,
    MqttClient,
    MqttBroker,
    BacnetClient,
    BacnetDevice,
    OpcuaClient,
    OpcuaServer,
    Dnp3Master,
    Dnp3Outstation,
    EnipClient,
    EnipAdapter,
    SerialMonitor,
    SerialDevice,
    S7Client,
    S7Server,
    NatsClient,
    NatsServer,
    BleClient,
    MtconnectClient,
    MtconnectAgent,
    FocasClient,
    FocasSimulator,
    SecsGemClient,
    SecsGemSimulator,
    CanClient,
    CanSimulator,
    CfxClient,
    CfxSimulator,
    HistorianClient,
}

impl EditorKind {
    /// The editor that makes a new connection of `protocol` in `role`, if
    /// the suite has one (not every protocol has a simulator).
    /// The protocol and role this editor makes a connection of.
    pub fn subject(self) -> Option<(Protocol, Role)> {
        Protocol::ALL.iter().copied().find_map(|protocol| {
            [Role::Client, Role::Simulator]
                .into_iter()
                .find(|role| Self::for_protocol(protocol, *role) == Some(self))
                .map(|role| (protocol, role))
        })
    }

    pub fn for_protocol(protocol: Protocol, role: Role) -> Option<Self> {
        Some(match (protocol, role) {
            (Protocol::Modbus, Role::Client) => Self::Master,
            (Protocol::Modbus, Role::Simulator) => Self::Slave,
            (Protocol::Mqtt, Role::Client) => Self::MqttClient,
            (Protocol::Mqtt, Role::Simulator) => Self::MqttBroker,
            (Protocol::Bacnet, Role::Client) => Self::BacnetClient,
            (Protocol::Bacnet, Role::Simulator) => Self::BacnetDevice,
            (Protocol::Opcua, Role::Client) => Self::OpcuaClient,
            (Protocol::Opcua, Role::Simulator) => Self::OpcuaServer,
            (Protocol::Dnp3, Role::Client) => Self::Dnp3Master,
            (Protocol::Dnp3, Role::Simulator) => Self::Dnp3Outstation,
            (Protocol::Enip, Role::Client) => Self::EnipClient,
            (Protocol::Enip, Role::Simulator) => Self::EnipAdapter,
            (Protocol::Serial, Role::Client) => Self::SerialMonitor,
            (Protocol::Serial, Role::Simulator) => Self::SerialDevice,
            (Protocol::S7, Role::Client) => Self::S7Client,
            (Protocol::S7, Role::Simulator) => Self::S7Server,
            (Protocol::Nats, Role::Client) => Self::NatsClient,
            (Protocol::Nats, Role::Simulator) => Self::NatsServer,
            (Protocol::Ble, Role::Client) => Self::BleClient,
            // The demo's peripherals are simulated behind the adapter.
            (Protocol::Ble, Role::Simulator) => return None,
            (Protocol::Mtconnect, Role::Client) => Self::MtconnectClient,
            (Protocol::Mtconnect, Role::Simulator) => Self::MtconnectAgent,
            (Protocol::Focas, Role::Client) => Self::FocasClient,
            (Protocol::Focas, Role::Simulator) => Self::FocasSimulator,
            (Protocol::SecsGem, Role::Client) => Self::SecsGemClient,
            (Protocol::SecsGem, Role::Simulator) => Self::SecsGemSimulator,
            (Protocol::Can, Role::Client) => Self::CanClient,
            (Protocol::Can, Role::Simulator) => Self::CanSimulator,
            (Protocol::Cfx, Role::Client) => Self::CfxClient,
            (Protocol::Cfx, Role::Simulator) => Self::CfxSimulator,
            (Protocol::Historian, Role::Client) => Self::HistorianClient,
            // A historian is only ever read.
            (Protocol::Historian, Role::Simulator) => return None,
        })
    }

    /// The editor of a saved connection.
    pub fn for_spec(spec: &SessionSpec) -> Self {
        match spec {
            SessionSpec::ModbusMaster(_) => Self::Master,
            SessionSpec::ModbusSlave(_) => Self::Slave,
            SessionSpec::MqttClient(_) => Self::MqttClient,
            SessionSpec::MqttBroker(_) => Self::MqttBroker,
            SessionSpec::BacnetClient(_) => Self::BacnetClient,
            SessionSpec::BacnetDevice(_) => Self::BacnetDevice,
            SessionSpec::OpcuaClient(_) => Self::OpcuaClient,
            SessionSpec::OpcuaServer(_) => Self::OpcuaServer,
            SessionSpec::Dnp3Master(_) => Self::Dnp3Master,
            SessionSpec::Dnp3Outstation(_) => Self::Dnp3Outstation,
            SessionSpec::EnipClient(_) => Self::EnipClient,
            SessionSpec::EnipAdapter(_) => Self::EnipAdapter,
            SessionSpec::SerialMonitor(_) => Self::SerialMonitor,
            SessionSpec::SerialDevice(_) => Self::SerialDevice,
            SessionSpec::S7Client(_) => Self::S7Client,
            SessionSpec::S7Server(_) => Self::S7Server,
            SessionSpec::NatsClient(_) => Self::NatsClient,
            SessionSpec::NatsServer(_) => Self::NatsServer,
            SessionSpec::BleClient(_) => Self::BleClient,
            SessionSpec::MtconnectClient(_) => Self::MtconnectClient,
            SessionSpec::MtconnectAgent(_) => Self::MtconnectAgent,
            SessionSpec::FocasClient(_) => Self::FocasClient,
            SessionSpec::FocasSimulator(_) => Self::FocasSimulator,
            SessionSpec::SecsGemClient(_) => Self::SecsGemClient,
            SessionSpec::SecsGemSimulator(_) => Self::SecsGemSimulator,
            SessionSpec::CanClient(_) => Self::CanClient,
            SessionSpec::CanSimulator(_) => Self::CanSimulator,
            SessionSpec::CfxClient(_) => Self::CfxClient,
            SessionSpec::CfxSimulator(_) => Self::CfxSimulator,
            SessionSpec::HistorianClient(_) => Self::HistorianClient,
        }
    }
}

pub struct BlockRow {
    pub name: Entity<TextInput>,
    pub start: Entity<TextInput>,
    pub count: Entity<TextInput>,
    pub area: Area,
    pub data_type: DataType,
    pub unit: String,
    /// From a register map; 1 for none.
    pub scale: f64,
    /// From a register map or a point list; 0 for none.
    pub offset: f64,
}

pub struct Editor {
    pub kind: EditorKind,
    pub editing: Option<ConnectionId>,
    pub name: Entity<TextInput>,
    pub transport: Transport,
    pub host: Entity<TextInput>,
    pub port: Entity<TextInput>,
    pub serial_port: Entity<TextInput>,
    pub baud: Entity<TextInput>,
    pub data_bits: u8,
    pub parity: vt_protocol::Parity,
    pub stop_bits: u8,
    pub unit: Entity<TextInput>,
    pub poll: Entity<TextInput>,
    pub timeout: Entity<TextInput>,
    pub word_order: WordOrder,
    pub blocks: Vec<BlockRow>,
    pub bind: Entity<TextInput>,
    pub registers: Entity<TextInput>,
    pub template: Option<String>,
    /// A point list's simulated values (the demo's Modbus simulator), kept.
    pub sim_points: Vec<vt_protocol::ModbusSimPoint>,
    /// New simulators: also save a client connection that polls it.
    pub add_client: bool,
    /// The first Delete press arms it; the second deletes.
    pub confirm_delete: bool,
    /// A team connection this account may not edit: saving keeps only the
    /// secrets entered, on this computer.
    pub locked: bool,
    /// A note above the buttons (a secret to enter, a team connection).
    pub notice: Option<SharedString>,
    pub bacnet: BacnetFields,
    pub error: Option<FormError>,
    subscriptions: Vec<Subscription>,
    pub mqtt: MqttFields,
    pub opcua: OpcuaFields,
    pub dnp3: Dnp3Fields,
    pub enip: EnipFields,
    pub serial: SerialFields,
    pub s7: S7Fields,
    pub nats: NatsFields,
    pub ble: BleFields,
    pub cnc: CncFields,
    pub secsgem: SecsGemFields,
    pub can: CanFields,
    pub historian: HistorianFields,
    pub cfx: CfxFields,
    /// "Find register map…": the AI register-map panel, shown in place of
    /// the Modbus form while open.
    pub register_map: Option<Box<super::register_map::RegisterMapPanel>>,
    /// Opened from a Voltrus Commissioning link: the point it is for, shown
    /// above the buttons.
    pub commissioning: Option<Box<vt_app_core::commissioning::CommissioningLink>>,
    /// The register library, in place of the Modbus form.
    pub library: Option<Box<super::library::LibraryPanel>>,
}

fn input(
    text: impl Into<SharedString>,
    placeholder: &'static str,
    kind: InputKind,
    mono: bool,
    cx: &mut Context<AppModel>,
) -> Entity<TextInput> {
    let text = text.into();
    cx.new(|cx| {
        let input = TextInput::new(cx)
            .text(text)
            .placeholder(placeholder)
            .kind(kind);
        if mono { input.mono() } else { input }
    })
}

impl Editor {
    /// `editing`: the connection to show, with its id when it is saved (a
    /// new one from a link has none).
    pub fn new(
        kind: EditorKind,
        editing: Option<(Option<ConnectionId>, String, SessionSpec)>,
        window: &mut Window,
        cx: &mut Context<AppModel>,
    ) -> Self {
        let id = editing.as_ref().and_then(|(id, _, _)| *id);
        let bacnet = BacnetFields::new(editing.as_ref().map(|(_, _, spec)| spec), cx);
        let opcua = OpcuaFields::new(editing.as_ref().map(|(_, _, spec)| spec), cx);
        let dnp3 = Dnp3Fields::new(editing.as_ref().map(|(_, _, spec)| spec), cx);
        let enip = EnipFields::new(editing.as_ref().map(|(_, _, spec)| spec), cx);
        let serial = SerialFields::new(editing.as_ref().map(|(_, _, spec)| spec), cx);
        let s7 = S7Fields::new(editing.as_ref().map(|(_, _, spec)| spec), cx);
        let nats_client = match editing.as_ref().map(|(_, _, spec)| spec) {
            Some(SessionSpec::NatsClient(spec)) => spec.clone(),
            _ => vt_protocol::NatsClientSpec::default(),
        };
        let nats_server = match editing.as_ref().map(|(_, _, spec)| spec) {
            Some(SessionSpec::NatsServer(spec)) => spec.clone(),
            _ => vt_protocol::NatsServerSpec::default(),
        };
        let ble = BleFields::new(editing.as_ref().map(|(_, _, spec)| spec), cx);
        let cnc = CncFields::new(editing.as_ref().map(|(_, _, spec)| spec), cx);
        let secsgem = SecsGemFields::new(editing.as_ref().map(|(_, _, spec)| spec), cx);
        let can = CanFields::new(editing.as_ref().map(|(_, _, spec)| spec), cx);
        let historian = HistorianFields::new(editing.as_ref().map(|(_, _, spec)| spec), cx);
        let cfx = CfxFields::new(editing.as_ref().map(|(_, _, spec)| spec), cx);
        let mut mqtt_client = MqttClientSpec::default();
        let mut mqtt_broker = MqttBrokerSpec::default();
        let (name, master, slave) = match editing {
            Some((_, name, SessionSpec::ModbusMaster(spec))) => {
                (name, spec, ModbusSlaveSpec::default())
            }
            Some((_, name, SessionSpec::ModbusSlave(spec))) => {
                (name, ModbusMasterSpec::default(), spec)
            }
            Some((_, name, SessionSpec::MqttClient(spec))) => {
                mqtt_client = spec;
                (
                    name,
                    ModbusMasterSpec::default(),
                    ModbusSlaveSpec::default(),
                )
            }
            Some((_, name, SessionSpec::MqttBroker(spec))) => {
                mqtt_broker = spec;
                (
                    name,
                    ModbusMasterSpec::default(),
                    ModbusSlaveSpec::default(),
                )
            }
            Some((_, name, SessionSpec::BacnetClient(_) | SessionSpec::BacnetDevice(_))) => (
                name,
                ModbusMasterSpec::default(),
                ModbusSlaveSpec::default(),
            ),
            Some((_, name, SessionSpec::OpcuaClient(_) | SessionSpec::OpcuaServer(_))) => (
                name,
                ModbusMasterSpec::default(),
                ModbusSlaveSpec::default(),
            ),
            Some((_, name, SessionSpec::Dnp3Master(_) | SessionSpec::Dnp3Outstation(_))) => (
                name,
                ModbusMasterSpec::default(),
                ModbusSlaveSpec::default(),
            ),
            Some((_, name, SessionSpec::EnipClient(_) | SessionSpec::EnipAdapter(_))) => (
                name,
                ModbusMasterSpec::default(),
                ModbusSlaveSpec::default(),
            ),
            Some((_, name, SessionSpec::SerialMonitor(_) | SessionSpec::SerialDevice(_))) => (
                name,
                ModbusMasterSpec::default(),
                ModbusSlaveSpec::default(),
            ),
            Some((_, name, SessionSpec::S7Client(_) | SessionSpec::S7Server(_))) => (
                name,
                ModbusMasterSpec::default(),
                ModbusSlaveSpec::default(),
            ),
            Some((_, name, SessionSpec::NatsClient(_) | SessionSpec::NatsServer(_))) => (
                name,
                ModbusMasterSpec::default(),
                ModbusSlaveSpec::default(),
            ),
            Some((
                _,
                name,
                SessionSpec::MtconnectClient(_)
                | SessionSpec::MtconnectAgent(_)
                | SessionSpec::FocasClient(_)
                | SessionSpec::FocasSimulator(_)
                | SessionSpec::SecsGemClient(_)
                | SessionSpec::SecsGemSimulator(_)
                | SessionSpec::CanClient(_)
                | SessionSpec::CanSimulator(_)
                | SessionSpec::CfxClient(_)
                | SessionSpec::CfxSimulator(_)
                | SessionSpec::HistorianClient(_),
            )) => (
                name,
                ModbusMasterSpec::default(),
                ModbusSlaveSpec::default(),
            ),
            Some((_, name, SessionSpec::BleClient(_))) => (
                name,
                ModbusMasterSpec::default(),
                ModbusSlaveSpec::default(),
            ),
            None => (
                match kind {
                    EditorKind::Master => "Modbus device".to_owned(),
                    EditorKind::Slave => "Modbus simulator".to_owned(),
                    EditorKind::MqttClient => "MQTT broker".to_owned(),
                    EditorKind::MqttBroker => "MQTT simulator".to_owned(),
                    EditorKind::BacnetClient => NEW_CLIENT_NAME.to_owned(),
                    EditorKind::BacnetDevice => NEW_DEVICE_NAME.to_owned(),
                    EditorKind::OpcuaClient => super::opcua::NEW_CLIENT_NAME.to_owned(),
                    EditorKind::OpcuaServer => super::opcua::NEW_SERVER_NAME.to_owned(),
                    EditorKind::Dnp3Master => NEW_MASTER_NAME.to_owned(),
                    EditorKind::Dnp3Outstation => NEW_OUTSTATION_NAME.to_owned(),
                    EditorKind::EnipClient => super::enip::NEW_CLIENT_NAME.to_owned(),
                    EditorKind::EnipAdapter => super::enip::NEW_ADAPTER_NAME.to_owned(),
                    EditorKind::SerialMonitor => super::serial::NEW_MONITOR_NAME.to_owned(),
                    EditorKind::SerialDevice => super::serial::NEW_SIMULATOR_NAME.to_owned(),
                    EditorKind::S7Client => NEW_S7_CLIENT_NAME.to_owned(),
                    EditorKind::S7Server => NEW_S7_SERVER_NAME.to_owned(),
                    EditorKind::NatsClient => "NATS server".to_owned(),
                    EditorKind::NatsServer => "NATS simulator".to_owned(),
                    EditorKind::BleClient => super::ble::NEW_CLIENT_NAME.to_owned(),
                    EditorKind::MtconnectClient => NEW_MTCONNECT_CLIENT_NAME.to_owned(),
                    EditorKind::MtconnectAgent => NEW_MTCONNECT_AGENT_NAME.to_owned(),
                    EditorKind::FocasClient => NEW_FOCAS_CLIENT_NAME.to_owned(),
                    EditorKind::FocasSimulator => NEW_FOCAS_SIMULATOR_NAME.to_owned(),
                    EditorKind::SecsGemClient => NEW_SECSGEM_CLIENT_NAME.to_owned(),
                    EditorKind::SecsGemSimulator => NEW_SECSGEM_SIMULATOR_NAME.to_owned(),
                    EditorKind::CanClient => NEW_CAN_CLIENT_NAME.to_owned(),
                    EditorKind::CanSimulator => NEW_CAN_SIMULATOR_NAME.to_owned(),
                    EditorKind::CfxClient => NEW_CFX_CLIENT_NAME.to_owned(),
                    EditorKind::CfxSimulator => NEW_CFX_SIMULATOR_NAME.to_owned(),
                    EditorKind::HistorianClient => NEW_HISTORIAN_NAME.to_owned(),
                },
                ModbusMasterSpec::default(),
                ModbusSlaveSpec {
                    template: Some("sma-inverter".into()),
                    ..ModbusSlaveSpec::default()
                },
            ),
        };
        let master = MasterForm::from_spec(&name, &master);
        let slave = SlaveForm::from_spec(&name, &slave);
        let unsigned = InputKind::Unsigned;
        let mut editor = Self {
            kind,
            editing: id,
            name: input(name, "Name", InputKind::Text, false, cx),
            transport: if kind == EditorKind::Slave {
                slave.transport
            } else {
                master.transport
            },
            host: input(master.host, "192.168.1.10", InputKind::Text, true, cx),
            port: input(
                if kind == EditorKind::Slave {
                    slave.port.clone()
                } else {
                    master.port
                },
                "502",
                unsigned,
                true,
                cx,
            ),
            serial_port: input(
                if kind == EditorKind::Slave {
                    slave.serial.port.clone()
                } else {
                    master.serial.port.clone()
                },
                "/dev/tty.usbserial-0001",
                InputKind::Text,
                true,
                cx,
            ),
            baud: input(
                if kind == EditorKind::Slave {
                    slave.baud.clone()
                } else {
                    master.baud
                },
                "9600",
                unsigned,
                true,
                cx,
            ),
            data_bits: master.serial.data_bits,
            parity: if kind == EditorKind::Slave {
                slave.serial.parity
            } else {
                master.serial.parity
            },
            stop_bits: if kind == EditorKind::Slave {
                slave.serial.stop_bits
            } else {
                master.serial.stop_bits
            },
            unit: input(
                if kind == EditorKind::Slave {
                    slave.unit_id.clone()
                } else {
                    master.unit_id
                },
                "1",
                unsigned,
                true,
                cx,
            ),
            poll: input(master.poll_ms, "1000", unsigned, true, cx),
            timeout: input(master.timeout_ms, "2000", unsigned, true, cx),
            word_order: master.word_order,
            blocks: Vec::new(),
            bind: input(slave.bind, "127.0.0.1", InputKind::Text, true, cx),
            registers: input(slave.registers, "200", unsigned, true, cx),
            template: slave.template,
            sim_points: slave.points,
            add_client: id.is_none(),
            confirm_delete: false,
            locked: false,
            notice: None,
            bacnet,
            error: None,
            subscriptions: Vec::new(),
            mqtt: MqttFields::new(&mqtt_client, &mqtt_broker, cx),
            opcua,
            dnp3,
            enip,
            serial,
            s7,
            nats: NatsFields::new(&nats_client, &nats_server, cx),
            ble,
            cnc,
            secsgem,
            can,
            historian,
            cfx,
            register_map: None,
            commissioning: None,
            library: None,
        };
        for block in master.blocks {
            editor.push_block(block, window, cx);
        }
        for field in [
            editor.name.clone(),
            editor.host.clone(),
            editor.port.clone(),
            editor.serial_port.clone(),
            editor.baud.clone(),
            editor.unit.clone(),
            editor.poll.clone(),
            editor.timeout.clone(),
            editor.bind.clone(),
            editor.registers.clone(),
        ]
        .into_iter()
        .chain(editor.mqtt.inputs())
        {
            editor.watch(&field, window, cx);
        }
        for field in editor.bacnet.inputs() {
            editor.watch(&field, window, cx);
        }
        for field in editor.opcua.inputs() {
            editor.watch(&field, window, cx);
        }
        for field in editor.dnp3.inputs() {
            editor.watch(&field, window, cx);
        }
        for field in editor.enip.inputs() {
            editor.watch(&field, window, cx);
        }
        for field in editor.serial.inputs() {
            editor.watch(&field, window, cx);
        }
        for field in editor.s7.inputs() {
            editor.watch(&field, window, cx);
        }
        editor.watch_s7_addresses(window, cx);
        for field in editor.nats.inputs() {
            editor.watch(&field, window, cx);
        }
        for field in editor.ble.inputs() {
            editor.watch(&field, window, cx);
        }
        for field in editor.cnc.inputs() {
            editor.watch(&field, window, cx);
        }
        for field in editor.secsgem.inputs() {
            editor.watch(&field, window, cx);
        }
        for field in editor.can.inputs() {
            editor.watch(&field, window, cx);
        }
        for field in editor.historian.inputs() {
            editor.watch(&field, window, cx);
        }
        for field in editor.cfx.inputs() {
            editor.watch(&field, window, cx);
        }
        editor.name.update(cx, |name, _| name.focus(window));
        editor
    }

    /// Enter saves, Escape closes, editing clears the error.
    fn watch(
        &mut self,
        field: &Entity<TextInput>,
        window: &mut Window,
        cx: &mut Context<AppModel>,
    ) {
        self.subscriptions.push(cx.subscribe_in(
            field,
            window,
            |model, _, event: &InputEvent, window, cx| match event {
                InputEvent::Submitted => model.save_editor(window, cx),
                InputEvent::Cancelled => model.close_overlay(window, cx),
                InputEvent::Changed => {
                    if let Some(editor) = model.editor_mut() {
                        editor.error = None;
                    }
                }
                InputEvent::Blurred => {}
            },
        ));
    }

    fn push_block(&mut self, block: BlockForm, window: &mut Window, cx: &mut Context<AppModel>) {
        let row = BlockRow {
            name: input(block.name, "Block name", InputKind::Text, false, cx),
            start: input(block.start, "0", InputKind::Unsigned, true, cx),
            count: input(block.count, "10", InputKind::Unsigned, true, cx),
            area: block.area,
            data_type: block.data_type,
            unit: block.unit,
            scale: block.scale,
            offset: block.offset,
        };
        for field in [row.name.clone(), row.start.clone(), row.count.clone()] {
            self.watch(&field, window, cx);
        }
        self.blocks.push(row);
    }

    /// A block from a register map, after the others.
    pub fn push_mapped_block(
        &mut self,
        block: BlockForm,
        window: &mut Window,
        cx: &mut Context<AppModel>,
    ) {
        self.push_block(block, window, cx);
    }

    /// Fill the Modbus form from `form`: name, link, unit, poll, timeout,
    /// word order and blocks (a register library map, a point list).
    pub fn apply_master_form(
        &mut self,
        form: MasterForm,
        window: &mut Window,
        cx: &mut Context<AppModel>,
    ) {
        let set = |field: &Entity<TextInput>, text: String, cx: &mut Context<AppModel>| {
            field.update(cx, |input, cx| input.set_text(text, cx));
        };
        set(&self.name, form.name, cx);
        self.transport = form.transport;
        set(&self.host, form.host, cx);
        set(&self.port, form.port, cx);
        set(&self.serial_port, form.serial.port.clone(), cx);
        set(&self.baud, form.baud, cx);
        self.data_bits = form.serial.data_bits;
        self.parity = form.serial.parity;
        self.stop_bits = form.serial.stop_bits;
        set(&self.unit, form.unit_id, cx);
        set(&self.poll, form.poll_ms, cx);
        set(&self.timeout, form.timeout_ms, cx);
        self.word_order = form.word_order;
        self.blocks.clear();
        for block in form.blocks {
            self.push_block(block, window, cx);
        }
    }

    pub fn add_block(&mut self, window: &mut Window, cx: &mut Context<AppModel>) {
        let current = self.block_forms(cx);
        self.push_block(next_block(&current), window, cx);
    }

    fn block_forms(&self, cx: &App) -> Vec<BlockForm> {
        self.blocks
            .iter()
            .map(|row| BlockForm {
                name: row.name.read(cx).value().to_owned(),
                area: row.area,
                start: row.start.read(cx).value().to_owned(),
                count: row.count.read(cx).value().to_owned(),
                data_type: row.data_type,
                unit: row.unit.clone(),
                scale: row.scale,
                offset: row.offset,
            })
            .collect()
    }

    fn text(field: &Entity<TextInput>, cx: &App) -> String {
        field.read(cx).value().to_owned()
    }

    pub fn master_form(&self, cx: &App) -> MasterForm {
        MasterForm {
            name: Self::text(&self.name, cx),
            transport: self.transport,
            host: Self::text(&self.host, cx),
            port: Self::text(&self.port, cx),
            serial: vt_protocol::SerialLink {
                port: Self::text(&self.serial_port, cx),
                baud: 0,
                data_bits: self.data_bits,
                parity: self.parity,
                stop_bits: self.stop_bits,
            },
            baud: Self::text(&self.baud, cx),
            unit_id: Self::text(&self.unit, cx),
            poll_ms: Self::text(&self.poll, cx),
            timeout_ms: Self::text(&self.timeout, cx),
            word_order: self.word_order,
            blocks: self.block_forms(cx),
        }
    }

    pub fn slave_form(&self, cx: &App) -> SlaveForm {
        SlaveForm {
            name: Self::text(&self.name, cx),
            transport: self.transport,
            bind: Self::text(&self.bind, cx),
            port: Self::text(&self.port, cx),
            serial: vt_protocol::SerialLink {
                port: Self::text(&self.serial_port, cx),
                baud: 0,
                data_bits: 8,
                parity: self.parity,
                stop_bits: self.stop_bits,
            },
            baud: Self::text(&self.baud, cx),
            unit_id: Self::text(&self.unit, cx),
            template: self.template.clone(),
            registers: Self::text(&self.registers, cx),
            points: self.sim_points.clone(),
        }
    }

    /// The validated session, or the first problem.
    pub fn build(&self, cx: &App) -> Result<(String, SessionSpec), FormError> {
        match self.kind {
            EditorKind::Master => self
                .master_form(cx)
                .build()
                .map(|(name, spec)| (name, SessionSpec::ModbusMaster(spec))),
            EditorKind::Slave => self
                .slave_form(cx)
                .build()
                .map(|(name, spec)| (name, SessionSpec::ModbusSlave(spec))),
            EditorKind::MqttClient => self
                .mqtt
                .client_form(Self::text(&self.name, cx), cx)
                .build()
                .map(|(name, spec)| (name, SessionSpec::MqttClient(spec))),
            EditorKind::MqttBroker => self
                .mqtt
                .broker_form(Self::text(&self.name, cx), cx)
                .build()
                .map(|(name, spec)| (name, SessionSpec::MqttBroker(spec))),
            EditorKind::BacnetClient => self
                .bacnet
                .client_form(Self::text(&self.name, cx), cx)
                .build()
                .map(|(name, spec)| (name, SessionSpec::BacnetClient(spec))),
            EditorKind::BacnetDevice => self
                .bacnet
                .device_form(Self::text(&self.name, cx), cx)
                .build()
                .map(|(name, spec)| (name, SessionSpec::BacnetDevice(spec))),
            EditorKind::OpcuaClient => self
                .opcua
                .client_form(Self::text(&self.name, cx), cx)
                .build()
                .map(|(name, spec)| (name, SessionSpec::OpcuaClient(spec))),
            EditorKind::OpcuaServer => self
                .opcua
                .server_form(Self::text(&self.name, cx), cx)
                .build()
                .map(|(name, spec)| (name, SessionSpec::OpcuaServer(spec))),
            EditorKind::Dnp3Master => self
                .dnp3
                .master_form(Self::text(&self.name, cx), cx)
                .build()
                .map(|(name, spec)| (name, SessionSpec::Dnp3Master(spec))),
            EditorKind::Dnp3Outstation => self
                .dnp3
                .outstation_form(Self::text(&self.name, cx), cx)
                .build()
                .map(|(name, spec)| (name, SessionSpec::Dnp3Outstation(spec))),
            EditorKind::EnipClient => self
                .enip
                .client_form(Self::text(&self.name, cx), cx)
                .build()
                .map(|(name, spec)| (name, SessionSpec::EnipClient(spec))),
            EditorKind::EnipAdapter => self
                .enip
                .adapter_form(Self::text(&self.name, cx), cx)
                .build()
                .map(|(name, spec)| (name, SessionSpec::EnipAdapter(spec))),
            EditorKind::SerialMonitor => self
                .serial
                .monitor_form(Self::text(&self.name, cx), cx)
                .build()
                .map(|(name, spec)| (name, SessionSpec::SerialMonitor(spec))),
            EditorKind::SerialDevice => self
                .serial
                .device_form(Self::text(&self.name, cx), cx)
                .build()
                .map(|(name, spec)| (name, SessionSpec::SerialDevice(spec))),
            EditorKind::S7Client => self
                .s7
                .client_form(Self::text(&self.name, cx), cx)
                .build()
                .map(|(name, spec)| (name, SessionSpec::S7Client(spec))),
            EditorKind::S7Server => self
                .s7
                .server_form(Self::text(&self.name, cx), cx)
                .build()
                .map(|(name, spec)| (name, SessionSpec::S7Server(spec))),
            EditorKind::NatsClient => self
                .nats
                .client_form(Self::text(&self.name, cx), cx)
                .build()
                .map(|(name, spec)| (name, SessionSpec::NatsClient(spec))),
            EditorKind::NatsServer => self
                .nats
                .server_form(Self::text(&self.name, cx), cx)
                .build()
                .map(|(name, spec)| (name, SessionSpec::NatsServer(spec))),
            EditorKind::BleClient => self
                .ble
                .form(Self::text(&self.name, cx), cx)
                .build()
                .map(|(name, spec)| (name, SessionSpec::BleClient(spec))),
            EditorKind::MtconnectClient => self
                .cnc
                .mtconnect_client_form(Self::text(&self.name, cx), cx)
                .build()
                .map(|(name, spec)| (name, SessionSpec::MtconnectClient(spec))),
            EditorKind::MtconnectAgent => self
                .cnc
                .mtconnect_agent_form(Self::text(&self.name, cx), cx)
                .build()
                .map(|(name, spec)| (name, SessionSpec::MtconnectAgent(spec))),
            EditorKind::FocasClient => self
                .cnc
                .focas_client_form(Self::text(&self.name, cx), cx)
                .build()
                .map(|(name, spec)| (name, SessionSpec::FocasClient(spec))),
            EditorKind::FocasSimulator => self
                .cnc
                .focas_simulator_form(Self::text(&self.name, cx), cx)
                .build()
                .map(|(name, spec)| (name, SessionSpec::FocasSimulator(spec))),
            EditorKind::SecsGemClient => self
                .secsgem
                .client_form(Self::text(&self.name, cx), cx)
                .build()
                .map(|(name, spec)| (name, SessionSpec::SecsGemClient(spec))),
            EditorKind::SecsGemSimulator => self
                .secsgem
                .simulator_form(Self::text(&self.name, cx), cx)
                .build()
                .map(|(name, spec)| (name, SessionSpec::SecsGemSimulator(spec))),
            EditorKind::CanClient => self
                .can
                .client_form(Self::text(&self.name, cx), cx)
                .build()
                .map(|(name, spec)| (name, SessionSpec::CanClient(spec))),
            EditorKind::CanSimulator => self
                .can
                .simulator_form(Self::text(&self.name, cx), cx)
                .build()
                .map(|(name, spec)| (name, SessionSpec::CanSimulator(spec))),
            EditorKind::CfxClient => self
                .cfx
                .client_form(Self::text(&self.name, cx), cx)
                .build()
                .and_then(cfx::check_client)
                .map(|(name, spec)| (name, SessionSpec::CfxClient(Box::new(spec)))),
            EditorKind::CfxSimulator => self
                .cfx
                .simulator_form(Self::text(&self.name, cx), cx)
                .build()
                .and_then(cfx::check_simulator)
                .map(|(name, spec)| (name, SessionSpec::CfxSimulator(Box::new(spec)))),
            EditorKind::HistorianClient => self
                .historian
                .form(Self::text(&self.name, cx), cx)
                .build()
                .map(|(name, spec)| (name, SessionSpec::HistorianClient(Box::new(spec)))),
        }
    }
}
