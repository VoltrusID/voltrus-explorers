//! Signed live readings for Voltrus Commissioning: this copy's device key,
//! the message it signs, the two calls it makes and the readings it keeps
//! until the server has them.
//!
//! The contract is `docs/live-verify-api.md` in Voltrus Commissioning; the
//! test vector there is checked below, so the two can't drift apart.
//!
//! Nothing is sent until the user starts a live check, and only to
//! Commissioning itself ([`trusted_origin`]): a link from elsewhere can't
//! collect signatures.

use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ed25519_dalek::{Signer as _, SigningKey};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Where signed readings may go.
pub const ORIGIN: &str = "https://app.commissioning.voltrus.id";
/// The item in the system's vault.
pub const VAULT_KEY: &str = "commissioning-device";
/// The readings waiting for the server, beside the workspace.
pub const QUEUE_FILE: &str = "commissioning-readings.json";
/// The most readings the server takes at once.
const BATCH: usize = 100;
const MAX_SOURCE: usize = 120;

/// The origin of a link's `report` URL, when it is Commissioning's (or this
/// computer's, for development).
pub fn trusted_origin(report: &str) -> Option<String> {
    let origin = report.strip_suffix("/api/v1/live/readings")?;
    let local = ["http://localhost:", "http://127.0.0.1:"]
        .iter()
        .any(|prefix| {
            origin
                .strip_prefix(prefix)
                .is_some_and(|port| port.parse::<u16>().is_ok())
        });
    (origin == ORIGIN || local).then(|| origin.to_owned())
}

/// This copy's signing key and the ids Commissioning gave it, as kept in the
/// system's vault.
#[derive(Clone)]
pub struct Device {
    key: SigningKey,
    /// (origin, device id).
    ids: Vec<(String, String)>,
}

#[derive(Serialize, Deserialize)]
struct Saved {
    seed: String,
    #[serde(default)]
    ids: Vec<(String, String)>,
}

impl Device {
    pub fn generate() -> Result<Self, String> {
        let mut seed = [0u8; 32];
        getrandom::fill(&mut seed).map_err(|error| format!("No random numbers: {error}"))?;
        Ok(Self {
            key: SigningKey::from_bytes(&seed),
            ids: Vec::new(),
        })
    }

    pub fn from_saved(text: &str) -> Option<Self> {
        let saved: Saved = serde_json::from_str(text).ok()?;
        let seed: [u8; 32] = URL_SAFE_NO_PAD.decode(saved.seed).ok()?.try_into().ok()?;
        Some(Self {
            key: SigningKey::from_bytes(&seed),
            ids: saved.ids,
        })
    }

    /// For the vault only: it holds the private key.
    pub fn to_saved(&self) -> String {
        json!(Saved {
            seed: URL_SAFE_NO_PAD.encode(self.key.to_bytes()),
            ids: self.ids.clone(),
        })
        .to_string()
    }

    /// The public key as Commissioning registers it.
    pub fn public_key(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.key.verifying_key().to_bytes())
    }

    /// The code shown here and on Commissioning's page, so the user connects
    /// this copy and not a key from someone else's link: the first 40 bits
    /// of the public key, e.g. `DVPN-ENZR`.
    pub fn code(&self) -> String {
        const LETTERS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
        let bits = self.key.verifying_key().to_bytes()[..5]
            .iter()
            .fold(0u64, |bits, byte| bits << 8 | u64::from(*byte));
        let mut code = String::new();
        for place in (0..8).rev() {
            if place == 3 {
                code.push('-');
            }
            code.push(char::from(LETTERS[(bits >> (place * 5) & 31) as usize]));
        }
        code
    }

    pub fn id(&self, origin: &str) -> Option<&str> {
        self.ids
            .iter()
            .find(|(at, _)| at == origin)
            .map(|(_, id)| id.as_str())
    }

    pub fn set_id(&mut self, origin: &str, id: Option<String>) {
        self.ids.retain(|(at, _)| at != origin);
        if let Some(id) = id {
            self.ids.push((origin.to_owned(), id));
        }
    }

    /// The page that connects this copy to the user's Commissioning account.
    pub fn connect_url(&self, origin: &str) -> String {
        let system = match std::env::consts::OS {
            "macos" => "Mac",
            "windows" => "Windows",
            _ => "Linux",
        };
        format!(
            "{origin}/settings?device_key={}&device_name=Voltrus%20Tools%20on%20{system}",
            self.public_key()
        )
    }

    /// `reading` signed for `project`, as the server takes it. `None` when
    /// this copy isn't connected to `origin`.
    pub fn sign(&self, origin: &str, project: &str, reading: &Reading) -> Option<Value> {
        let device = self.id(origin)?;
        let mut body = json!({
            "point": reading.point,
            "value": reading.value.json(),
            "quality": "good",
            "timestamp": reading.timestamp,
            "source": reading.source.chars().take(MAX_SOURCE).collect::<String>(),
            "device": device,
        });
        if let Some(raw) = &reading.raw {
            body["raw"] = raw.json();
        }
        let mut message = body.clone();
        message["v"] = json!(1);
        message["project"] = json!(project);
        let signature = self.key.sign(canonical(&message).as_bytes());
        body["signature"] = json!(URL_SAFE_NO_PAD.encode(signature.to_bytes()));
        Some(body)
    }
}

/// One value read from a controller.
#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    /// The I/O list's tag.
    pub point: String,
    pub value: ReadValue,
    /// ISO 8601, UTC, with milliseconds.
    pub timestamp: String,
    /// What read it and where: `voltrus-tools/1.8.0 s7 10.3.1.10:102 IW264`.
    pub source: String,
    pub raw: Option<Raw>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ReadValue {
    State(bool),
    Number(f64),
}

impl ReadValue {
    /// A number both sides write the same way. A 32-bit value read as 64-bit
    /// is shown as the controller has it (20.1, not 20.100000381).
    pub fn number(value: f64) -> Option<Self> {
        #[allow(clippy::cast_possible_truncation, clippy::float_cmp)]
        let short = (f64::from(value as f32) == value)
            .then(|| (value as f32).to_string().parse::<f64>().ok())
            .flatten()
            .unwrap_or(value);
        // Outside this JavaScript switches to an exponent; no signal is there.
        if !short.is_finite() || short.abs() >= 1e21 {
            return None;
        }
        Some(Self::Number(if short.abs() < 1e-6 { 0.0 } else { short }))
    }

    fn json(self) -> Value {
        match self {
            Self::State(on) => json!(on),
            Self::Number(value) => json!(value),
        }
    }
}

/// The Modbus registers a value was decoded from.
#[derive(Clone, Debug, PartialEq)]
pub struct Raw {
    pub area: &'static str,
    pub address: u16,
    pub registers: Vec<u16>,
    pub word_order: &'static str,
    pub scale: f64,
}

impl Raw {
    fn json(&self) -> Value {
        json!({
            "area": self.area, "address": self.address, "registers": self.registers,
            "word_order": self.word_order, "scale": self.scale,
        })
    }
}

/// Sorted keys, no spaces, numbers as JavaScript writes them.
fn canonical(value: &Value) -> String {
    match value {
        Value::Number(number) => match number.as_f64() {
            // Rust writes the same shortest digits; only the sign of zero differs.
            Some(0.0) => "0".to_owned(),
            Some(float) if number.is_f64() => format!("{float}"),
            _ => number.to_string(),
        },
        Value::Array(items) => {
            let items: Vec<String> = items.iter().map(canonical).collect();
            format!("[{}]", items.join(","))
        }
        Value::Object(fields) => {
            let mut fields: Vec<_> = fields.iter().collect();
            fields.sort_by_key(|(key, _)| *key);
            let fields: Vec<String> = fields
                .into_iter()
                .map(|(key, value)| format!("{}:{}", json!(key), canonical(value)))
                .collect();
            format!("{{{}}}", fields.join(","))
        }
        other => other.to_string(),
    }
}

/// A signed reading the server hasn't answered yet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Waiting {
    /// Numbers the readings of this computer, to match answers to checks.
    pub id: u64,
    pub origin: String,
    pub project: String,
    pub reading: Value,
}

/// The waiting readings, on disk so a closed app or a site without internet
/// loses none. The server takes them for 30 days.
#[derive(Default)]
pub struct Queue {
    /// `None` keeps them in memory (demo runs and tests).
    path: Option<PathBuf>,
    waiting: Vec<Waiting>,
    next: u64,
}

impl Queue {
    /// The queue beside the workspace. A file that can't be read is set
    /// aside, never overwritten: it may hold evidence.
    pub fn open(dir: &Path) -> Self {
        let path = dir.join(QUEUE_FILE);
        let waiting: Vec<Waiting> = match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|error| {
                eprintln!("commissioning: {QUEUE_FILE} is unreadable ({error}); set aside");
                let _ = std::fs::rename(&path, path.with_extension("unreadable.json"));
                Vec::new()
            }),
            Err(_) => Vec::new(),
        };
        Self {
            next: waiting.iter().map(|w| w.id + 1).max().unwrap_or(0),
            waiting,
            path: Some(path),
        }
    }

    pub fn len(&self) -> usize {
        self.waiting.len()
    }

    pub fn is_empty(&self) -> bool {
        self.waiting.is_empty()
    }

    pub fn waiting(&self) -> &[Waiting] {
        &self.waiting
    }

    /// Keep a reading; its id. `Err` when it could not be written to disk
    /// (it is still sent while the app runs).
    pub fn push(
        &mut self,
        origin: &str,
        project: &str,
        reading: Value,
    ) -> (u64, Result<(), String>) {
        let id = self.next;
        self.next += 1;
        self.waiting.push(Waiting {
            id,
            origin: origin.to_owned(),
            project: project.to_owned(),
            reading,
        });
        (id, self.save())
    }

    /// The server answered these for good.
    pub fn remove(&mut self, ids: &[u64]) -> Result<(), String> {
        self.waiting.retain(|waiting| !ids.contains(&waiting.id));
        self.save()
    }

    fn save(&self) -> Result<(), String> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let write = || -> std::io::Result<()> {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let staging = path.with_extension("saving");
            std::fs::write(&staging, json!(self.waiting).to_string())?;
            std::fs::rename(&staging, path)
        };
        write().map_err(|error| error.to_string())
    }
}

/// What the server says about a reading.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Recorded. `verified`: the point is verified live now (or was).
    Recorded {
        verified: bool,
        reason: Option<String>,
    },
    /// The device isn't registered (any more).
    NotConnected,
    Refused(String),
}

/// The server's answer to one reading, in the app's words.
#[cfg_attr(not(any(feature = "license", feature = "store")), allow(dead_code))]
fn outcome(answer: &Value) -> Outcome {
    let text = |key: &str| answer.get(key).and_then(Value::as_str);
    match text("error") {
        // Sent before, and the answer got lost.
        Some("duplicate") => Outcome::Recorded {
            verified: false,
            reason: Some("it already had this reading; open the project to see the point".into()),
        },
        Some("unknown_device" | "device_revoked") => Outcome::NotConnected,
        Some(error) => Outcome::Refused(
            match error {
                "not_a_member" => "You are not a member of this project in Commissioning.",
                "forbidden" => "Your role or area in this project can't check this point.",
                "unknown_point" => "The I/O list no longer has a point with this tag.",
                "in_future" => "This computer's clock is ahead. Set it right and check again.",
                "too_old" => "This reading waited more than 30 days. Check the point again.",
                "bad_signature" => "Commissioning could not verify the signature.",
                other => return Outcome::Refused(format!("Commissioning refused it ({other}).")),
            }
            .to_owned(),
        ),
        None => Outcome::Recorded {
            verified: text("status") == Some("verified"),
            reason: text("reason").map(str::to_owned),
        },
    }
}

/// The two calls to Commissioning (blocking; off the UI thread).
pub trait Service: Send + Sync {
    /// The id of the device with this public key; `None`: not registered.
    fn find_device(&self, origin: &str, public_key: &str) -> Result<Option<String>, String>;
    /// Post signed readings of one project; the answers in the same order.
    fn post(&self, origin: &str, project: &str, readings: &[Value])
    -> Result<Vec<Outcome>, String>;
}

/// Send everything that waits, project by project. The answers by id; what
/// the server could not take now is left out and stays.
pub fn send(service: &dyn Service, waiting: &[Waiting]) -> Vec<(u64, Outcome)> {
    let mut groups: Vec<(&str, &str, Vec<&Waiting>)> = Vec::new();
    for item in waiting {
        match groups.iter_mut().find(|(origin, project, items)| {
            *origin == item.origin && *project == item.project && items.len() < BATCH
        }) {
            Some((_, _, items)) => items.push(item),
            None => groups.push((&item.origin, &item.project, vec![item])),
        }
    }
    let mut answers = Vec::new();
    for (origin, project, items) in groups {
        let readings: Vec<Value> = items.iter().map(|item| item.reading.clone()).collect();
        match service.post(origin, project, &readings) {
            Ok(outcomes) => answers.extend(items.iter().map(|item| item.id).zip(outcomes)),
            Err(error) => eprintln!("commissioning: readings stay queued: {error}"),
        }
    }
    answers
}

/// Commissioning over HTTPS.
pub struct Http;

#[cfg(any(feature = "license", feature = "store"))]
impl Http {
    /// The status and JSON answer; `Err` when there was none.
    fn call(
        build: impl FnOnce(&reqwest::Client) -> reqwest::RequestBuilder,
    ) -> Result<(u16, Value), String> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| error.to_string())?;
        runtime.block_on(async {
            let client = reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(20))
                .redirect(reqwest::redirect::Policy::none())
                .user_agent(concat!("VoltrusTools/", env!("CARGO_PKG_VERSION")))
                .build()
                .map_err(|error| error.to_string())?;
            let answer = build(&client)
                .send()
                .await
                .map_err(|error| error.to_string())?;
            let status = answer.status().as_u16();
            let body = answer
                .json()
                .await
                .map_err(|error| format!("answered {status}: {error}"))?;
            Ok((status, body))
        })
    }
}

#[cfg(any(feature = "license", feature = "store"))]
impl Service for Http {
    fn find_device(&self, origin: &str, public_key: &str) -> Result<Option<String>, String> {
        let url = format!("{origin}/api/v1/live/device?key={public_key}");
        let (status, body) = Self::call(|client| client.get(url))?;
        match status {
            200 => Ok(body.get("id").and_then(Value::as_str).map(str::to_owned)),
            404 => Ok(None),
            _ => Err(format!("answered {status}")),
        }
    }

    fn post(
        &self,
        origin: &str,
        project: &str,
        readings: &[Value],
    ) -> Result<Vec<Outcome>, String> {
        let url = format!("{origin}/api/v1/live/readings");
        let body = json!({ "project": project, "readings": readings });
        let (status, answer) = Self::call(|client| client.post(url).json(&body))?;
        match status {
            200 => {
                let results = answer.get("results").and_then(Value::as_array);
                let results = results.filter(|results| results.len() == readings.len());
                results
                    .map(|results| results.iter().map(outcome).collect())
                    .ok_or_else(|| "the answer has no results".to_owned())
            }
            // Busy or broken: later. Anything else won't change by waiting.
            408 | 429 | 500.. => Err(format!("answered {status}")),
            404 => Ok(vec![
                Outcome::Refused(
                    "This project no longer exists in Commissioning.".into()
                );
                readings.len()
            ]),
            _ => {
                let message = answer.get("message").and_then(Value::as_str);
                let message = message.unwrap_or("Commissioning refused the reading.");
                Ok(vec![Outcome::Refused(message.into()); readings.len()])
            }
        }
    }
}

/// Source builds talk to devices only, never to Voltrus.
#[cfg(not(any(feature = "license", feature = "store")))]
impl Service for Http {
    fn find_device(&self, _: &str, _: &str) -> Result<Option<String>, String> {
        Err("This build doesn't connect to Voltrus.".into())
    }
    fn post(&self, _: &str, _: &str, _: &[Value]) -> Result<Vec<Outcome>, String> {
        Err("This build doesn't connect to Voltrus.".into())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    const REPORT: &str = "https://app.commissioning.voltrus.id/api/v1/live/readings";

    /// The device of the contract's test vector.
    fn device() -> Device {
        let seed: Vec<u8> = (1..=32).collect();
        let mut device =
            Device::from_saved(&json!({ "seed": URL_SAFE_NO_PAD.encode(seed) }).to_string())
                .unwrap();
        device.set_id(ORIGIN, Some("dev_0123456789abcdef0123".into()));
        device
    }

    fn reading(value: ReadValue) -> Reading {
        Reading {
            point: "LT-1101".into(),
            value,
            timestamp: "2026-12-06T08:00:00.000Z".into(),
            source: "voltrus-tools/s7-explorer 2.1.0".into(),
            raw: None,
        }
    }

    #[test]
    fn the_contracts_test_vector() {
        let device = device();
        assert_eq!(
            device.public_key(),
            "ebVWLo_mVPlAeLES6KmLp5AfhTrmlb7X4OORC60ElmQ"
        );
        let signed = device
            .sign(
                ORIGIN,
                "3f9c2b1e-0000-4000-8000-000000000001",
                &reading(ReadValue::Number(42.5)),
            )
            .unwrap();
        assert_eq!(
            signed["signature"],
            "iwvffhjd8ZUVJI2u06BHz8MhpUI1T3ZK7kiCf5hupwxP2VJpiEGAQrAn-JdW1b5T06ElA3WPMo6R_IKufIF_CA"
        );
        assert!(signed.get("project").is_none() && signed.get("v").is_none());
    }

    #[test]
    fn messages_are_written_as_javascript_writes_them() {
        let text = |value: f64| match ReadValue::number(value) {
            Some(value) => canonical(&value.json()),
            None => "none".into(),
        };
        for (value, expected) in [
            (0.0, "0"),
            (-0.0, "0"),
            (100.0, "100"),
            (-12.5, "-12.5"),
            (f64::from(20.1_f32), "20.1"),
            (0.1 + 0.2, "0.30000000000000004"),
            (0.000_012_5, "0.0000125"),
            (1e-9, "0"),
            (4_294_967_295.0, "4294967295"),
            (1e20, "100000000000000000000"),
            (1e21, "none"),
            (f64::NAN, "none"),
        ] {
            assert_eq!(text(value), expected, "{value}");
        }
        assert_eq!(
            canonical(&json!({ "b": [1, 0.5, null], "a": "°\"\u{1}\n", "aa": true })),
            r#"{"a":"°\"\u0001\n","aa":true,"b":[1,0.5,null]}"#
        );
        let raw = Raw {
            area: "holding",
            address: 100,
            registers: vec![16938, 0],
            word_order: "ABCD",
            scale: 1.0,
        };
        assert_eq!(
            canonical(&raw.json()),
            r#"{"address":100,"area":"holding","registers":[16938,0],"scale":1,"word_order":"ABCD"}"#
        );
    }

    #[test]
    fn the_key_survives_the_vault_and_shows_a_code() {
        let mut one = Device::generate().unwrap();
        assert_ne!(one.public_key(), Device::generate().unwrap().public_key());
        assert!(
            one.sign(ORIGIN, "p", &reading(ReadValue::State(true)))
                .is_none(),
            "not connected yet"
        );
        one.set_id(ORIGIN, Some("dev_1".into()));
        let back = Device::from_saved(&one.to_saved()).unwrap();
        assert_eq!(back.public_key(), one.public_key());
        assert_eq!(back.id(ORIGIN), Some("dev_1"));
        assert_eq!(back.id("http://localhost:1"), None);
        assert!(Device::from_saved("{}").is_none() && Device::from_saved("x").is_none());
        // 79 b5 56 2e 8f; Commissioning's page shows the same (src/shared/pairing.ts).
        assert_eq!(device().code(), "F6TN-CBMF");
        assert!(
            device().connect_url(ORIGIN).starts_with(
                "https://app.commissioning.voltrus.id/settings?device_key=ebVWLo_mVPl"
            )
        );
    }

    #[test]
    fn readings_only_go_to_commissioning() {
        assert_eq!(trusted_origin(REPORT).as_deref(), Some(ORIGIN));
        assert_eq!(
            trusted_origin("http://localhost:8977/api/v1/live/readings").as_deref(),
            Some("http://localhost:8977")
        );
        for other in [
            "https://app.commissioning.voltrus.id.evil.example/api/v1/live/readings",
            "https://evil.example/api/v1/live/readings",
            "http://app.commissioning.voltrus.id/api/v1/live/readings",
            "http://localhost:1@evil.example/api/v1/live/readings",
            "https://app.commissioning.voltrus.id/api/v1/other",
        ] {
            assert_eq!(trusted_origin(other), None, "{other}");
        }
    }

    #[test]
    fn answers_in_the_apps_words() {
        assert_eq!(
            outcome(&json!({ "result": "already", "status": "verified" })),
            Outcome::Recorded {
                verified: true,
                reason: None
            }
        );
        assert_eq!(
            outcome(
                &json!({ "result": "partial", "status": "partial", "reason": "still needed: 50 %" })
            ),
            Outcome::Recorded {
                verified: false,
                reason: Some("still needed: 50 %".into())
            }
        );
        assert_eq!(
            outcome(&json!({ "error": "device_revoked" })),
            Outcome::NotConnected
        );
        assert!(
            matches!(outcome(&json!({ "error": "in_future" })), Outcome::Refused(text) if text.contains("clock"))
        );
    }

    /// Takes everything for project `ok`; `down` can't be reached.
    struct Fake(Mutex<Vec<usize>>);
    impl Service for Fake {
        fn find_device(&self, _: &str, _: &str) -> Result<Option<String>, String> {
            Ok(None)
        }
        fn post(&self, _: &str, project: &str, readings: &[Value]) -> Result<Vec<Outcome>, String> {
            self.0.lock().unwrap().push(readings.len());
            if project == "down" {
                return Err("offline".into());
            }
            Ok(vec![Outcome::NotConnected; readings.len()])
        }
    }

    #[test]
    fn the_queue_outlives_the_app_and_keeps_what_was_not_answered() {
        let dir = tempfile::tempdir().unwrap();
        let mut queue = Queue::open(dir.path());
        for n in 0..101 {
            queue.push(ORIGIN, "ok", json!(n)).1.unwrap();
        }
        let (down, saved) = queue.push(ORIGIN, "down", json!("x"));
        saved.unwrap();
        drop(queue);

        let mut queue = Queue::open(dir.path());
        assert_eq!(queue.len(), 102);
        let fake = Fake(Mutex::default());
        let answers = send(&fake, queue.waiting());
        assert_eq!(*fake.0.lock().unwrap(), [100, 1, 1], "at most 100 at once");
        assert_eq!(answers.len(), 101);
        let ids: Vec<u64> = answers.into_iter().map(|(id, _)| id).collect();
        queue.remove(&ids).unwrap();
        assert_eq!(queue.waiting()[0].id, down);
        assert_eq!(
            Queue::open(dir.path()).push(ORIGIN, "ok", json!(0)).0,
            down + 1
        );
    }

    /// Against a real Commissioning (its own repository, run locally):
    /// `COMMISSIONING_TEST='<origin> <session cookie> <project> <AI tag> <lo> <hi>'`.
    #[cfg(any(feature = "license", feature = "store"))]
    #[test]
    #[ignore = "needs a local Voltrus Commissioning"]
    fn a_real_server_verifies_the_point() {
        let given = std::env::var("COMMISSIONING_TEST").unwrap();
        let [origin, cookie, project, tag, lo, hi] =
            given.split(' ').collect::<Vec<_>>().try_into().unwrap();
        let (lo, hi): (f64, f64) = (lo.parse().unwrap(), hi.parse().unwrap());
        assert!(trusted_origin(&format!("{origin}/api/v1/live/readings")).is_some());
        let mut device = Device::generate().unwrap();
        assert_eq!(Http.find_device(origin, &device.public_key()), Ok(None));
        // What the page does when the user confirms the code.
        let (status, _) = Http::call(|client| {
            client
                .post(format!("{origin}/api/me/devices"))
                .header("cookie", cookie)
                .json(&json!({ "name": "test", "public_key": device.public_key() }))
        })
        .unwrap();
        assert_eq!(status, 201);
        let id = Http.find_device(origin, &device.public_key()).unwrap();
        device.set_id(origin, Some(id.unwrap()));

        let mut queue = Queue::default();
        // 33.3 % proves nothing; the other values are awkward on purpose.
        for (nth, part) in [0.333, 0.0, 0.5, 1.0].into_iter().enumerate() {
            #[allow(clippy::cast_possible_truncation)]
            let value = f64::from((lo + (hi - lo) * part) as f32);
            let now = chrono_free_iso(nth);
            let reading = Reading {
                point: tag.into(),
                value: ReadValue::number(value).unwrap(),
                timestamp: now,
                source: "voltrus-tools/test s7 10.0.0.1:102 · °C \"x\"".into(),
                raw: Some(Raw {
                    area: "holding",
                    address: 1,
                    registers: vec![0, 65535],
                    word_order: "CDAB",
                    scale: 0.1,
                }),
            };
            queue.push(
                origin,
                project,
                device.sign(origin, project, &reading).unwrap(),
            );
        }
        let answers = send(&Http, queue.waiting());
        let verified: Vec<bool> = answers
            .iter()
            .map(|(_, outcome)| match outcome {
                Outcome::Recorded { verified, .. } => *verified,
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(verified, [false, false, false, true]);
        // The answer got lost: sent again, recorded once.
        let again = send(&Http, queue.waiting());
        assert!(again.iter().all(|(_, outcome)| matches!(
            outcome,
            Outcome::Recorded { reason: Some(reason), .. } if reason.contains("already had")
        )));
    }

    /// Now plus `nth` milliseconds, as ISO 8601.
    #[cfg(any(feature = "license", feature = "store"))]
    fn chrono_free_iso(nth: usize) -> String {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap();
        let (secs, ms) = (now.as_secs(), now.subsec_millis() as usize);
        let day = i64::try_from(secs / 86_400).unwrap() + 719_468;
        let era = day / 146_097;
        let doe = day - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = yoe + era * 400 + i64::from(month <= 2);
        let date = doy - (153 * mp + 2) / 5 + 1;
        let (h, m, s) = (secs / 3600 % 24, secs / 60 % 60, secs % 60);
        let ms = (ms + nth).min(999);
        format!("{year}-{month:02}-{date:02}T{h:02}:{m:02}:{s:02}.{ms:03}Z")
    }

    #[test]
    fn an_unreadable_queue_is_set_aside() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(QUEUE_FILE), "[{").unwrap();
        assert!(Queue::open(dir.path()).is_empty());
        assert!(
            dir.path()
                .join("commissioning-readings.unreadable.json")
                .exists()
        );
    }
}
