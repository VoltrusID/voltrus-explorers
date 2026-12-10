# Microsoft Store listing: Voltrus Tools (draft)

Draft for Partner Center, not submitted. Copy is taken from voltrus.id/voltrus-tools/ (December 2026).
Prices are the site's; check them against the console before submitting. Two languages: English (en-us)
and Indonesian (id-id). Partner Center field limits are in brackets.

## Properties

| Field | Value |
| --- | --- |
| Category | Developer tools (subcategory: none). Alternative: Utilities & tools |
| Privacy policy URL | https://voltrus.id/voltrus-tools/privacy/ (the app's own policy; it lists the daily usage ping, the update check, sign-in, sync and AI requests. https://voltrus.id/privacy/#voltrus-tools carries the same text) |
| Website | https://voltrus.id/voltrus-tools/ |
| Support contact | https://voltrus.id/support/ |
| Product declarations | "This app depends on non-Microsoft drivers or NT services": **no**. "Accessible": no claim yet. Uses a third-party purchase API: **yes** (see Certification notes) |
| System requirements | Windows 10 version 1809 (build 17763) or later, x64 or ARM64. Network: local network access for devices and simulators. Bluetooth LE adapter optional. Serial (COM) port or USB-serial adapter optional. CAN: a supported USB-CAN adapter (candleLight/gs_usb) optional |
| Display mode | Desktop only |

## Pricing and availability

- Base price: **Free**. Free trial: none in the Store (the app has its own 14-day Pro trial).
- Markets: all.
- Visibility: public, but submit with "Make this product available but not discoverable" first if the owner wants a
  soft launch.
- No Store add-ons. Pro is sold through the Voltrus account (voltrus.id checkout, Polar), as in the direct download.
  Store policy 10.8.1 and 10.8.6 (Store Policies 7.20) allow this for non-game PC apps; 10.8.4 asks the listing to
  state the kinds of purchases and price range (done in the descriptions below).

## Certification notes (Submission options → Notes for certification)

```
Voltrus Tools is a desktop (Win32) app packaged as MSIX. It needs runFullTrust to open serial (COM) ports,
Bluetooth LE devices, USB-CAN adapters and raw TCP/UDP sockets to industrial devices (Modbus, OPC UA, S7,
EtherNet/IP, BACnet, DNP3 and others).

No hardware is needed to test it: on the start screen choose "Try demo" (or press Ctrl+K and type "demo").
The app starts simulated Modbus, OPC UA, MQTT and S7 devices on this computer and a watch list over them; it works
without an account. The 14-day trial (no account needed) unlocks every other protocol and simulator for testing.

Sign-in is optional. Community (Modbus, MQTT and OPC UA clients) works without an account, and a 14-day trial of
every Pro feature starts without an account. Voltrus Tools Pro is a subscription sold through the Voltrus
account (secure third-party checkout on voltrus.id, payments by Polar). The app shows the price and opens the
checkout in the browser; it collects no payment data itself. The app does not update itself in the Store build.

Usage data: once a day the app sends an anonymous usage ping to dl-voltrus-tools.voltrus.id (app version, system,
plan, the build "ms-store" and a random install ID made by the app; nothing about devices, connections or the
account). A notice on first launch says so, with "Turn off" and a link to the privacy policy; Settings > Privacy
turns it off at any time. Privacy policy: https://voltrus.id/voltrus-tools/privacy/

The voltrus.exe app execution alias is the app's command-line tool (same package, no Start menu entry).
```

Restricted capability justification (runFullTrust), if asked separately:

```
Voltrus Tools is a Win32 desktop app packaged as MSIX. Full trust is needed for serial ports, Bluetooth LE,
USB-CAN adapters and raw network sockets to industrial devices and simulators on the local network.
```

## Age rating (IARC questionnaire)

Category: **App (not a game)**, utility / productivity.

| Question (IARC, paraphrased) | Answer |
| --- | --- |
| Violence, fear, blood, sexuality, nudity, crude humour, profanity | No |
| Controlled substances (drugs, alcohol, tobacco) | No |
| Gambling or simulated gambling | No |
| Users can interact or exchange content with each other (chat, posts, user-generated content shared with others) | No. Team workspace sync shares register maps between members of the same paying team; there is no public sharing, chat or messaging. If the questionnaire counts sharing within a team, answer yes and say "files shared with invited team members only" |
| Shares the user's current physical location with other users | No |
| Allows purchase of digital goods | Yes (Voltrus Tools Pro subscription and AI Plus add-on, through the Voltrus account) |
| Unrestricted internet access (web browser, search engine) | No |
| Personal information collected or shared | An e-mail address when the user signs in to a Voltrus account (optional); not shared with other users. The anonymous daily usage ping (random install ID, version, system, plan) is not personal information and is not shared |
| Content generated by AI shown to the user | Yes, AI Plus imports register maps from PDF manuals (optional, signed-in, paid add-on with 3 free imports). Not open-ended chat |

Expected rating: IARC 3+ / PEGI 3 / ESRB Everyone.

## Store listing: English (en-us)

**Product name** (reserved name): Voltrus Tools

**Short title** [50]: Voltrus Tools

**Short description** [1,000]:

```
Poll, simulate and trend 15 industrial protocols, from Modbus to CAN, in one native app. Modbus, MQTT and
OPC UA clients are free forever, for commercial use too. Voltrus Tools Pro adds the other protocols, a
simulator for each, network scan and more, with a 14-day free trial.
```

**Description** [10,000]:

```
Voltrus Tools is a protocol test bench for automation, controls and commissioning engineers. Poll, simulate and
trend fifteen industrial protocols in one native, GPU-drawn app: no browser engine inside, and no hardware needed to
start.

Community: free forever
• Modbus TCP and RTU, MQTT and OPC UA clients
• Commercial use allowed, no account, no sign-in
• A 14-day trial of everything in Pro, once

Voltrus Tools Pro (subscription)
• Fifteen protocol clients in one window: Modbus TCP/RTU, MQTT with Sparkplug B, OPC UA, BACnet/IP, Siemens S7,
  EtherNet/IP, DNP3, CAN bus with DBC decoding, NATS, serial, Bluetooth LE, MTConnect, FANUC (Beta), SECS/GEM (Beta)
  and IPC-CFX
• A simulator for every protocol except Bluetooth LE: run a PLC, meter, drive, broker or genset on your own computer
  and test against it
• Network scan for Modbus, OPC UA, MQTT, EtherNet/IP, S7 and BACnet devices (read-only)
• Historian reader: Ignition SQL tag history next to the live PLC (read-only)
• Report export to CSV, or a self-contained HTML report that prints to A4 PDF
• Demo plant: one click starts a simulated device and a client polling it
• Workspace sync and register libraries with your Voltrus account
• voltrus command-line tool and local MCP server for AI agents, from any terminal

In every plan
• Try demo: simulated Modbus, OPC UA, MQTT and S7 devices on your computer and a watch list over them, no hardware
• Live trends for any point while it polls
• Inspector: a value's raw registers and its last minute; set or hold the value
• Watch list: pin points from any connection; rows that stop updating turn red with "Stale since"
• Command palette: every connection, simulator, demo and command one shortcut away (Ctrl+K)

Prices and purchases
Voltrus Tools is free to download. Voltrus Tools Pro is a subscription bought through your Voltrus account on
voltrus.id (not through the Microsoft Store): US$12 per month or US$99 per year (Rp 109.000 per month or
Rp 889.000 per year in Indonesia); Team US$149 per seat per year, at least 2 seats. AI Plus, an optional add-on that
imports register maps from PDF manuals, is US$10 per seat per month or US$99 per seat per year, with 3 free imports
for every account. Prices may change; the app and voltrus.id show the current ones.

Stop paying any time and keep a working version: yearly plans earn a fallback licence at once, monthly plans after 12
months in a row. When the trial ends without a subscription, the app goes back to Community; your connections and
files stay.

Privacy
Your connections, values, trends and logs stay on your computer; there is no analytics library and no crash
reporting. Once a day the app sends an anonymous usage ping (app version, system, plan and a random install ID) so we
can count copies in use. The app tells you on first launch, and you can turn it off there or in Settings > Privacy.
Signing in, synced connections and AI features send only what the privacy policy lists:
https://voltrus.id/voltrus-tools/privacy/

CAN, IPC-CFX, FANUC and SECS/GEM have not yet been tested on real equipment.
```

**What's new in this version** [1,500]: use the version's entry from `changes/released/voltrus-tools/<version>.md`.

**Product features** [20 × 200]:

1. Modbus TCP/RTU, MQTT and OPC UA clients free forever, commercial use included
2. Fifteen industrial protocols in one native app, from Modbus to CAN
3. A simulator for each protocol: test against a PLC, meter, drive or broker on your PC
4. Try demo: simulated devices and a watch list on your PC, no hardware needed
5. Live trends, raw registers and set/hold in the inspector
6. Watch list that flags stale values
7. Network scan for Modbus, OPC UA, MQTT, EtherNet/IP, S7 and BACnet devices
8. CAN bus with DBC decoding
9. CSV and printable HTML reports
10. Command-line tool and local MCP server for AI agents (Pro)
11. x64 and ARM64, Windows 10 and 11

**Search terms** [7 × 30; 21 words in total]:

```
modbus
opc ua
mqtt
plc simulator
industrial protocol
bacnet
scada test
```

**Copyright and trademark info** [200]: © 2026 PT Joyo Digitama Solusi. Voltrus is a trademark of PT Joyo Digitama Solusi.

**Additional licence terms**: leave empty (the app's licence is in the package's Licenses folder), or link
https://voltrus.id/terms/ if the site has terms of use.

**Developed by**: PT Joyo Digitama Solusi

## Store listing: Indonesian (id-id)

**Nama produk**: Voltrus Tools

**Deskripsi singkat** [1.000]:

```
Polling, simulasi, dan tren 15 protokol industri, dari Modbus sampai CAN, dalam satu aplikasi native. Klien Modbus,
MQTT, dan OPC UA gratis selamanya, termasuk untuk penggunaan komersial. Voltrus Tools Pro menambah protokol lainnya,
simulator untuk setiap protokol, pemindaian jaringan, dan lainnya, dengan uji coba gratis 14 hari.
```

**Deskripsi** [10.000]:

```
Voltrus Tools adalah bangku uji protokol untuk engineer otomasi, kontrol, dan commissioning. Polling, simulasikan,
dan lihat tren lima belas protokol industri dalam satu aplikasi native yang digambar dengan GPU: tanpa mesin browser
di dalamnya, dan tanpa perangkat keras untuk mulai.

Community: gratis selamanya
• Klien Modbus TCP dan RTU, MQTT, dan OPC UA
• Boleh untuk penggunaan komersial, tanpa akun, tanpa login
• Uji coba 14 hari untuk semua fitur Pro, satu kali

Voltrus Tools Pro (langganan)
• Lima belas klien protokol dalam satu jendela: Modbus TCP/RTU, MQTT dengan Sparkplug B, OPC UA, BACnet/IP,
  Siemens S7, EtherNet/IP, DNP3, CAN bus dengan dekode DBC, NATS, serial, Bluetooth LE, MTConnect, FANUC (Beta),
  SECS/GEM (Beta), dan IPC-CFX
• Simulator untuk setiap protokol kecuali Bluetooth LE: jalankan PLC, meter, drive, broker, atau genset di komputer
  Anda sendiri dan uji terhadapnya
• Pemindaian jaringan untuk perangkat Modbus, OPC UA, MQTT, EtherNet/IP, S7, dan BACnet (hanya baca)
• Pembaca historian: riwayat tag Ignition SQL di samping PLC yang sedang berjalan (hanya baca)
• Ekspor laporan ke CSV, atau laporan HTML mandiri yang bisa dicetak ke PDF A4
• Demo plant: satu klik menjalankan perangkat simulasi dan klien yang mem-polling-nya
• Sinkronisasi workspace dan pustaka register dengan akun Voltrus Anda
• Alat baris perintah voltrus dan server MCP lokal untuk agen AI, dari terminal mana pun

Di setiap paket
• Try demo: perangkat Modbus, OPC UA, MQTT, dan S7 simulasi di komputer Anda beserta watch list-nya, tanpa perangkat keras
• Tren langsung untuk titik mana pun selama polling
• Inspector: register mentah sebuah nilai dan satu menit terakhirnya; set atau tahan nilainya
• Watch list: sematkan titik dari koneksi mana pun; baris yang berhenti diperbarui berubah merah dengan "Stale since"
• Command palette: setiap koneksi, simulator, demo, dan perintah dalam satu pintasan (Ctrl+K)

Harga dan pembelian
Voltrus Tools gratis diunduh. Voltrus Tools Pro adalah langganan yang dibeli lewat akun Voltrus Anda di voltrus.id
(bukan lewat Microsoft Store): Rp 109.000 per bulan atau Rp 889.000 per tahun (US$12 per bulan atau US$99 per tahun
di luar Indonesia); Team Rp 1.329.000 per kursi per tahun, minimal 2 kursi. AI Plus, add-on opsional untuk mengimpor
peta register dari manual PDF, US$10 per kursi per bulan atau US$99 per kursi per tahun, dengan 3 impor gratis untuk
setiap akun. Harga dapat berubah; aplikasi dan voltrus.id menampilkan harga terbaru.

Berhenti berlangganan kapan saja dan tetap punya versi yang berfungsi: paket tahunan langsung mendapat lisensi
fallback, paket bulanan setelah 12 bulan berturut-turut. Jika uji coba berakhir tanpa langganan, aplikasi kembali ke
Community; koneksi dan file Anda tetap ada.

Privasi
Koneksi, nilai, tren, dan log Anda tetap di komputer Anda; tidak ada pustaka analitik dan tidak ada laporan crash.
Sekali sehari aplikasi mengirim ping penggunaan anonim (versi aplikasi, sistem, paket, dan ID instalasi acak) agar
kami bisa menghitung salinan yang dipakai. Aplikasi memberi tahu saat pertama dibuka, dan Anda bisa mematikannya di
sana atau di Settings > Privacy. Login, sinkronisasi koneksi, dan fitur AI hanya mengirim yang tercantum di kebijakan
privasi: https://voltrus.id/voltrus-tools/privacy/

CAN, IPC-CFX, FANUC, dan SECS/GEM belum diuji pada peralatan sungguhan.
```

**Fitur produk** [20 × 200]:

1. Klien Modbus TCP/RTU, MQTT, dan OPC UA gratis selamanya, termasuk penggunaan komersial
2. Lima belas protokol industri dalam satu aplikasi native, dari Modbus sampai CAN
3. Simulator untuk setiap protokol: uji terhadap PLC, meter, drive, atau broker di PC Anda
4. Try demo: perangkat simulasi dan watch list di PC Anda, tanpa perangkat keras
5. Tren langsung, register mentah, dan set/tahan nilai di inspector
6. Watch list yang menandai nilai basi
7. Pemindaian jaringan untuk perangkat Modbus, OPC UA, MQTT, EtherNet/IP, S7, dan BACnet
8. CAN bus dengan dekode DBC
9. Laporan CSV dan HTML yang bisa dicetak
10. Alat baris perintah dan server MCP lokal untuk agen AI (Pro)
11. x64 dan ARM64, Windows 10 dan 11

**Kata kunci pencarian** [7 × 30]:

```
modbus
opc ua
mqtt
simulator plc
protokol industri
bacnet
scada
```

## Screenshots and art

Partner Center needs at least 1 desktop screenshot (1366 × 768 or larger, PNG, under 50 MB); up to 10 are shown.
Use 1920 × 1080 (16:9) from the Windows build, light theme, with a short caption each (caption field, 200 chars).
`.github/workflows/voltrus-tools.yml` already takes Windows screenshots of `--demo` scenarios at 1440 × 900; switch
them to 1920 × 1080 for the Store, or take them on a real Windows machine.

| # | Scenario | Caption (EN) | Caption (ID) |
| --- | --- | --- | --- |
| 1 | Start screen with the protocol picker | Pick a protocol. Connect, simulate or run a demo. | Pilih protokol. Hubungkan, simulasikan, atau jalankan demo. |
| 2 | Demo plant polling, live trend open | Every value, live, with its raw registers. | Setiap nilai, langsung, dengan register mentahnya. |
| 3 | Inspector on a Modbus register (raw bytes, last minute, set/hold) | Inspect, set or hold any value. | Periksa, set, atau tahan nilai apa pun. |
| 4 | A simulator (S7 or Modbus) serving, with its client | Be the other side of the wire. | Jadilah sisi lain kabel. |
| 5 | Watch list with a stale row | See the value that stopped updating. | Lihat nilai yang berhenti diperbarui. |
| 6 | Command palette (Ctrl+K) | Everything is one Ctrl+K away. | Semua ada dalam satu Ctrl+K. |
| 7 | CAN bus with a DBC loaded | CAN bus, decoded with your DBC. | CAN bus, didekode dengan DBC Anda. |
| 8 | Network scan results (Pro) | Find Modbus, OPC UA, S7 and BACnet devices on the network. | Temukan perangkat Modbus, OPC UA, S7, dan BACnet di jaringan. |
| 9 | OPC UA browser / address-space inventory | Browse and export an OPC UA address space. | Jelajahi dan ekspor address space OPC UA. |
| 10 | Pro sheet showing Community / Pro / prices | Free Community, Pro when you need it. | Community gratis, Pro saat Anda butuh. |

Use the Windows caption (title bar and Ctrl+K, not ⌘K) and the demo data only: no customer names, plants or real IP
addresses.

Store logos: `store/StoreLogo-300x300.png` (1:1 app tile icon, 300 × 300). Optional, for promotion: 1920 × 1080
"Super hero art" (16:9) and 1080 × 1080 / 720 × 1080 box art. Not needed for the first submission.

## Before submitting: things to fix or decide

- **Privacy policy** (policy 10.5.1): voltrus-landing #119 rewrites https://voltrus.id/voltrus-tools/privacy/ and adds
  a Voltrus Tools section to https://voltrus.id/privacy/ from the code (ping, update check, sign-in, sync, AI, the
  Microsoft Store), and fixes the FAQ's "no telemetry". Check it is live before submitting. The Store build sends the
  daily usage ping with `build=ms-store` from 1.4.9 (`vt-store/src/ping.rs`), shows a first-launch notice about it
  (1.4.9), and turns it off in Settings > Privacy, the notice's "Turn off" or `VOLTRUS_NO_PING=1`. The listing
  discloses it in the description ("Privacy" paragraph, both languages) and in the certification notes.
- **Site Windows section** says the builds are not code-signed and SmartScreen may warn; once the Store listing is
  live, point Windows users to the Store link first.
- Team price: the site says US$149 per seat per year (minimum 2). Older plans said US$499 for 5 seats. Use whatever
  the console sells on the day of submission.
