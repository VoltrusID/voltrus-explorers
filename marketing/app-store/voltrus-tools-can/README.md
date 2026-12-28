# Voltrus Tools: CAN bus in the Mac App Store listing (draft)

Status, 28 Dec 2026: the en-US description, keywords and promotional text are saved on version 1.6.1 while it waits for
review (App Store Connect accepts text edits in that state). Screenshots are locked until the next version. App id
6827042077.

## When each part can go in

- **en-US texts**: in 1.6.1 since 28 Dec 2026, with "adds simulators" instead of "adds a simulator for every protocol"
  (BLE and NATS have none).
- **Screenshots, other languages**: with the next version after 1.6.1. Adding a screenshot in Waiting for Review gives a 409.

## Screenshots

1.6.1 already carries a CAN screenshot at position 5 (`05-can.png`, "New: CAN bus."), captured from 1.1.0.

| File | Headline / sub-line | Place |
|---|---|---|
| `05-can-dbc.png` (recommended) | CAN bus, decoded with your DBC. / J1939 engine data by name and unit, with the raw frame beside it. | Replaces `05-can.png` at position 5. "New" goes stale; this one shows what the tool does: a decoded signal and its frame. |
| `06-can-simulator.png` (optional) | A CAN bus without hardware. / A simulated genset and its client, frame by frame on a virtual bus. | Follows it at position 6; OPC UA, MQTT and the palette move down one (9 in all, the limit is 10). |

Recommendation: use only the first. CAN then stays one screenshot of eight, behind the multi-protocol ones, in line with
what we told App Review in [the 4.3 reply](../voltrus-tools-4.3-reply.md). Positions 1 to 4 stay as they are.

Both are 1440 x 900 RGB PNG without alpha, an accepted Mac size and the size of the current set. The windows are unedited
captures of the `can-inspector` and `can-traffic` demo scenes (built-in genset simulator on a virtual bus), from the
`voltrus-tools-screenshots` artifact of CI run 50259613511 at 4704a486, the 1.6.1 commit. The frame is that of the
current `05-can.png`; the text is set in Inter.

The other seven screenshots in 1.6.1 still show "Voltrus Tools 1.1.0" and the old icon. Refresh them in the same version,
or the new CAN shot will look different from its neighbours.

## What the CAN text may claim (checked in the code at 4704a486)

- Mac adapters: SLCAN (CANable, CANUSB, USBtin) and gs_usb/candleLight, plus the virtual bus. Not SocketCAN (Linux
  only) and not PEAK PCAN (CAN Explorer on Windows only).
- **No adapter is recorded as tested on real hardware**: PR #57 says so and the CANable checklist has no results.
  The description says this. Remove the sentence once the adapters are tested.
- J1939: yes, a DBC's messages match by parameter group.
- **CANopen and OBD-II: do not claim them for the client.** Their labels are in the shared `mt-can` crate, but Voltrus
  Tools does not use them. Only the simulator plays a CANopen node and OBD-II answers.
- CAN is a Pro tool. The new text avoids "beta" (App Review guideline 2.2 is about betas) and states what is
  untested instead. The 1.6.1 release notes do call CAN a beta.

## Text, old and new

The JSON files beside this folder hold the full new text. App Store Connect has only en-US. The de-DE, ja and zh-Hans
drafts still described 1.0.0 (one-time unlock, no subscription), so their descriptions are rewritten from 1.6.1.
No native speaker has checked the translations.

In the en-US keywords, `industrial` makes room for `dbc,j1939`: the subtitle "10 industrial protocols, 1 app" already
has that word. If the subtitle changes, look at this again. The en-US privacy line changes because 1.6.1 sends a daily
usage ping and no longer needs an account to buy Pro.

### en-US (old = 1.6.1, in review)

| Field | Old | New |
|---|---|---|
| Keywords | plc,scada,s7,dnp3,ethernetip,sparkplug,nats,serial,rs485,ble,simulator,canbus,automation,industrial (99) | plc,scada,s7,dnp3,ethernetip,sparkplug,nats,serial,rs485,ble,simulator,canbus,dbc,j1939,automation (98) |
| Promotional text | Free Modbus, MQTT and OPC UA clients. Pro adds a simulator for every protocol plus S7, BACnet, DNP3, EtherNet/IP, CAN, BLE, serial, CNC and SECS/GEM. 14 days free. (163) | Free Modbus, MQTT and OPC UA clients. Pro adds simulators plus S7, BACnet, DNP3, EtherNet/IP, CAN bus with DBC, BLE, serial, CNC and SECS/GEM. 14 days free. (156) |
| Description: CAN paragraph, before "Try every Pro tool free" | (CAN appears only as a word in the two Pro lists) | CAN BUS (PRO): read CAN and CAN FD through an SLCAN adapter (CANable, CANUSB, USBtin) or a gs_usb/candleLight adapter. Load a DBC file and signals appear by name and unit, J1939 parameter groups included, with the raw frame trace beside them. Send frames or DBC messages. No adapter? A simulated diesel genset plays on a virtual bus inside the app. CAN has been tested on that virtual bus; the adapters have not yet been tested on real hardware. |
| Description: privacy line | Privacy: no analytics, no tracking. Signing in with a Voltrus account is needed only to subscribe. | Privacy: no tracking. The app sends one anonymous usage ping a day, which you can turn off in Settings. A Voltrus account is optional; only the AI Plus add-on and cloud services need one. |

### de-DE (old = repo draft, never in App Store Connect)

| Field | Old | New |
|---|---|---|
| Keywords | sps,scada,s7,dnp3,ethernetip,sparkplug,nats,seriell,rs485,ble,simulator,hmi,iot,feldbus,opcua,mqtt (98) | sps,scada,s7,dnp3,ethernetip,sparkplug,nats,seriell,rs485,ble,simulator,canbus,feldbus,opcua,mqtt (97) |
| Promotional text | Modbus, MQTT, BACnet, OPC UA, S7, EtherNet/IP, DNP3, NATS, seriell und Bluetooth LE abfragen, simulieren und trenden in einer Mac-App. 14 Tage kostenlos testen. (160) | Modbus-, MQTT- und OPC-UA-Client kostenlos. Pro: Simulatoren sowie S7, BACnet, DNP3, EtherNet/IP, CAN-Bus mit DBC, BLE, seriell, CNC und SECS/GEM. 14 Tage gratis. (162) |
| Description: CAN paragraph | (none) | CAN-BUS (PRO): CAN und CAN FD über einen SLCAN-Adapter (CANable, CANUSB, USBtin) oder einen gs_usb-/candleLight-Adapter lesen. Mit einer DBC-Datei erscheinen Signale mit Name und Einheit, auch J1939-Parametergruppen, daneben die rohen Frames. Frames oder DBC-Nachrichten senden. Kein Adapter? Ein simuliertes Dieselaggregat läuft auf einem virtuellen Bus in der App. CAN wurde auf diesem virtuellen Bus getestet; die Adapter wurden noch nicht an echter Hardware getestet. |
| Description: rest | Describes 1.0.0: one-time unlock, no subscription, no account | Translation of the 1.6.1 en-US description; full text in the JSON |

### ja (old = repo draft, never in App Store Connect)

| Field | Old | New |
|---|---|---|
| Keywords | PLC,シーケンサ,SCADA,S7,DNP3,EtherNetIP,Sparkplug,NATS,シリアル通信,RS485,BLE,シミュレータ,HMI,IoT,FA (84) | PLC,シーケンサ,SCADA,S7,DNP3,EtherNetIP,Sparkplug,NATS,シリアル通信,RS485,BLE,シミュレータ,HMI,IoT,FA,CANバス,DBC (94) |
| Promotional text | Modbus、MQTT、BACnet、OPC UA、S7、EtherNet/IP、DNP3、NATS、シリアル、Bluetooth LE の機器を、1 つの Mac アプリでポーリング、シミュレーション、トレンド表示。14 日間無料でお試しいただけます。 (127) | Modbus、MQTT、OPC UA クライアントは無料。Pro ではシミュレータと、S7、BACnet、DNP3、EtherNet/IP、CAN バス (DBC 対応)、BLE、シリアル、CNC、SECS/GEM を追加。14 日間無料でお試しいただけます。 (130) |
| Description: CAN paragraph | (none) | CAN バス (PRO): SLCAN アダプタ (CANable、CANUSB、USBtin) または gs_usb/candleLight アダプタで CAN と CAN FD を読み取ります。DBC ファイルを読み込むと、J1939 のパラメータグループを含む信号が名前と単位付きで表示され、生フレームも並べて確認できます。フレームや DBC メッセージの送信も可能です。アダプタがなくても、アプリ内の仮想バスでディーゼル発電機のシミュレータを動かせます。CAN はこの仮想バスで動作確認済みですが、アダプタの実機での動作確認はまだ行っていません。 |
| Description: rest | Describes 1.0.0: one-time unlock, no subscription, no account | Translation of the 1.6.1 en-US description; full text in the JSON |

### zh-Hans (old = repo draft, never in App Store Connect)

| Field | Old | New |
|---|---|---|
| Keywords | PLC,上位机,调试工具,串口,RS485,蓝牙,MQTT,OPC UA,西门子,仿真,组态,物联网,工控,自动化,Modbus (64) | PLC,上位机,调试工具,串口,RS485,蓝牙,MQTT,OPC UA,西门子,仿真,组态,物联网,工控,自动化,Modbus,CAN总线,DBC,J1939 (80) |
| Promotional text | 在一个 Mac 应用中轮询、模拟并绘制 Modbus、MQTT、BACnet、OPC UA、S7、EtherNet/IP、DNP3、NATS、串口和蓝牙 LE 设备的趋势。可免费试用 14 天。 (97) | Modbus、MQTT 和 OPC UA 客户端免费。Pro 增加模拟器，以及 S7、BACnet、DNP3、EtherNet/IP、CAN 总线（支持 DBC）、BLE、串口、CNC 和 SECS/GEM。免费试用 14 天。 (114) |
| Description: CAN paragraph | (none) | CAN 总线（PRO）：通过 SLCAN 适配器（CANable、CANUSB、USBtin）或 gs_usb/candleLight 适配器读取 CAN 和 CAN FD。加载 DBC 文件后，信号会显示名称和单位，包括 J1939 参数组，并可同时查看原始帧。可发送帧或 DBC 报文。没有适配器？应用内的虚拟总线可运行模拟柴油发电机组。CAN 功能已在该虚拟总线上测试；适配器尚未在真实硬件上测试。 |
| Description: rest | Describes 1.0.0: one-time unlock, no subscription, no account | Translation of the 1.6.1 en-US description; full text in the JSON |
