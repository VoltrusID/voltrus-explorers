//! AI register mapping: the Connect assistant's register-map lookup
//! (`POST /api/connect/ai/register-map`, contract: voltrus-console
//! `docs/connect-ai.md`), as plain data the app shows and confirms.
//!
//! It is a cloud service: [`crate::account::Account::register_map`] and
//! [`crate::account::Account::ai_status`] ask the server nothing unless
//! [`crate::Entitlements::cloud_services`] holds (an active subscription or
//! Team seat; never the trial, the fallback licence, the old unlock or
//! Community). The console also checks the entitlement and counts the
//! request against the account's monthly quota.
//!
//! Only the manufacturer, the model and the manual text the user pasted are
//! sent. The answer only reads and suggests: each block names the document
//! and the line it came from, and nothing reaches a connection until the
//! user picks the blocks and adds them.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Bump when the consent text changes: everyone is asked again.
pub const CONSENT_VERSION: u32 = 1;
/// Bump when the column-mapping consent text changes (a register list's
/// header and a few rows sent to have its columns mapped).
pub const COLUMNS_CONSENT_VERSION: u32 = 1;
/// Bump when the chat consent text changes (the live values and log lines
/// the assistant reads sent with a chat turn).
pub const CHAT_CONSENT_VERSION: u32 = 1;
/// The longest manual text the console reads.
pub const MAX_MANUAL_TEXT: usize = 30_000;

/// What the app asks: the device, and optionally the register table pasted
/// from its manual (`source_text`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RegisterMapRequest {
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manufacturer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_text: Option<String>,
}

impl RegisterMapRequest {
    /// The request for what the user typed, trimmed; the reason it can't be
    /// sent otherwise (nothing is sent then).
    pub fn new(manufacturer: &str, model: &str, manual: &str) -> Result<Self, String> {
        let model = model.trim();
        if model.chars().count() < 2 {
            return Err("Enter the device's model, e.g. PM5560.".into());
        }
        if model.chars().count() > 120 {
            return Err("The model is too long.".into());
        }
        let manufacturer = manufacturer.trim();
        let manual = manual.trim();
        if manual.chars().count() > MAX_MANUAL_TEXT {
            return Err(format!(
                "The manual text is too long: at most {MAX_MANUAL_TEXT} characters."
            ));
        }
        Ok(Self {
            model: model.to_owned(),
            manufacturer: (!manufacturer.is_empty()).then(|| manufacturer.to_owned()),
            source_text: (!manual.is_empty()).then(|| manual.to_owned()),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiArea {
    Holding,
    Input,
    Coil,
    Discrete,
}

impl AiArea {
    pub fn is_bit(self) -> bool {
        matches!(self, Self::Coil | Self::Discrete)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiType {
    Uint16,
    Int16,
    Int32,
    Float32,
    Float64,
}

impl AiType {
    /// Registers one value spans.
    pub fn words(self) -> u16 {
        match self {
            Self::Uint16 | Self::Int16 => 1,
            Self::Int32 | Self::Float32 => 2,
            Self::Float64 => 4,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Uint16 => "UInt16",
            Self::Int16 => "Int16",
            Self::Int32 => "Int32",
            Self::Float32 => "Float32",
            Self::Float64 => "Float64",
        }
    }
}

/// `big` AB CD, `little` CD AB (low word first), `swapped` BA DC.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiWordOrder {
    #[default]
    Big,
    Little,
    Swapped,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    High,
    Medium,
    #[default]
    Low,
}

impl Confidence {
    pub fn name(self) -> &'static str {
        match self {
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
        }
    }
}

/// Where a block came from: a page the console fetched (`web`) or the text
/// the user pasted (`user`), and the line quoted from it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct BlockSource {
    #[serde(default)]
    pub origin: String,
    #[serde(default)]
    pub title: String,
    /// The manufacturer's own site.
    #[serde(default)]
    pub vendor: bool,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default, deserialize_with = "text_or_number")]
    pub page: Option<String>,
    #[serde(default)]
    pub quote: String,
}

impl BlockSource {
    /// "PM5560 manual, page 12" or "Your manual text".
    pub fn label(&self) -> String {
        let title = if self.origin == "user" || self.title.is_empty() {
            "Your manual text".to_owned()
        } else {
            self.title.clone()
        };
        match &self.page {
            Some(page) => format!("{title}, page {page}"),
            None => title,
        }
    }
}

fn text_or_number<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(match Option::<Value>::deserialize(d)? {
        Some(Value::String(text)) if !text.trim().is_empty() => Some(text),
        Some(Value::Number(number)) => Some(number.to_string()),
        _ => None,
    })
}

/// A proposed read block. There is no field for a write.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AiBlock {
    pub name: String,
    pub area: AiArea,
    /// Zero-based protocol address.
    pub address: u16,
    /// Registers (bits for coils and discrete inputs).
    pub quantity: u16,
    #[serde(rename = "type")]
    pub data_type: AiType,
    #[serde(default)]
    pub word_order: AiWordOrder,
    #[serde(default)]
    pub scale: Option<f64>,
    #[serde(default)]
    pub unit: Option<String>,
    /// The number as the manual prints it.
    #[serde(default)]
    pub documented_address: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub confidence: Confidence,
    #[serde(default)]
    pub source: Option<BlockSource>,
}

impl AiBlock {
    /// Values the block reads: one per bit, or per `words()` registers.
    pub fn values(&self) -> u16 {
        if self.area.is_bit() {
            self.quantity
        } else {
            self.quantity / self.data_type.words()
        }
    }
}

/// A document the answer used.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SourceRef {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub vendor: bool,
}

/// The lookup's `result`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RegisterMap {
    /// `found` or `no_source`.
    pub found: bool,
    pub blocks: Vec<AiBlock>,
    pub sources: Vec<SourceRef>,
    pub notes: Option<String>,
    /// Nothing is stored for this model and no manual text was sent: ask
    /// for the register table (costs nothing).
    pub needs_manual: bool,
    /// Served from the console's per-model cache (costs nothing).
    pub cached: bool,
    /// Blocks in the answer this app could not read (an unknown type or
    /// area); left out.
    pub skipped: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
pub struct KindQuota {
    #[serde(default)]
    pub used: u32,
    #[serde(default)]
    pub limit: u32,
    #[serde(default)]
    pub remaining: u32,
}

/// The account's monthly allowance.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Quota {
    #[serde(default)]
    pub period: String,
    /// Milliseconds since the epoch: the 1st of next month, UTC.
    #[serde(default)]
    pub resets_at: i64,
    #[serde(default)]
    pub text: KindQuota,
    #[serde(default)]
    pub image: KindQuota,
}

impl Quota {
    /// "296 of 300 requests left this month, resets Jan 1."
    pub fn line(&self) -> String {
        format!(
            "{} of {} requests left this month, resets {}.",
            self.text.remaining,
            self.text.limit,
            reset_date(self.resets_at)
        )
    }
}

/// `GET /api/connect/ai/status`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AiStatus {
    /// The feature flag is on for this account.
    pub enabled: bool,
    pub entitled: bool,
    pub quota: Option<Quota>,
    /// Room left under the console's global monthly cap.
    pub capacity: bool,
    /// How AI is sold now: `addon` (AI Plus) or `pro`; `None` from older
    /// consoles.
    pub plan_mode: Option<String>,
    /// The AI Plus add-on.
    pub ai_plus: bool,
    /// A Pro subscriber kept on AI at the AI Plus switch.
    pub grandfathered: bool,
    /// Free AI imports left of [`AiStatus::free_limit`] (everyone gets 3).
    pub free_left: Option<u32>,
    pub free_limit: Option<u32>,
}

impl AiStatus {
    /// Whether a dropped manual may be sent: AI Plus, grandfathered Pro,
    /// Pro in `pro` mode, or a free import left.
    pub fn may_extract(&self) -> bool {
        self.ai_plus
            || self.grandfathered
            || (self.plan_mode.as_deref() == Some("pro") && self.entitled)
            || self.free_left.is_some_and(|left| left > 0)
            || (self.plan_mode.is_none() && self.entitled)
    }

    /// Whether chat may run: AI Plus (own or a team pool seat), or a paid
    /// Pro in `pro` mode. Not the free imports, not grandfathered Pro.
    pub fn may_chat(&self) -> bool {
        self.ai_plus || (self.plan_mode.as_deref() == Some("pro") && self.entitled)
    }

    pub fn from_json(value: &Value) -> Self {
        let enabled = value.get("enabled").and_then(Value::as_bool) == Some(true);
        // The plan fields sit at the top level, or in the knowledge
        // service's object (`knowledge`).
        let field = |name: &str| {
            value
                .get(name)
                .or_else(|| value.pointer(&format!("/knowledge/{name}")))
                .cloned()
        };
        let free = field("free_imports");
        let count = |value: Option<&Value>| {
            value
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
        };
        let (free_left, free_limit) = match &free {
            Some(Value::Object(_)) => (
                count(free.as_ref().and_then(|free| free.get("left"))),
                count(free.as_ref().and_then(|free| free.get("limit"))),
            ),
            other => (count(other.as_ref()), None),
        };
        Self {
            plan_mode: field("plan_mode").and_then(|mode| mode.as_str().map(str::to_owned)),
            ai_plus: field("ai_plus").and_then(|flag| flag.as_bool()) == Some(true),
            grandfathered: field("grandfathered").and_then(|flag| flag.as_bool()) == Some(true),
            free_left,
            free_limit,
            enabled,
            entitled: enabled && value.get("entitled").and_then(Value::as_bool) != Some(false),
            quota: value
                .get("quota")
                .and_then(|quota| Quota::deserialize(quota).ok()),
            capacity: value
                .pointer("/capacity/available")
                .and_then(Value::as_bool)
                != Some(false),
        }
    }
}

/// A lookup's answer and the allowance left after it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RegisterMapAnswer {
    pub map: RegisterMap,
    pub quota: Option<Quota>,
}

impl RegisterMapAnswer {
    /// [`Self::from_json`] for the console's reply as text.
    pub fn parse(text: &str) -> Result<Self, AiError> {
        let value: Value = serde_json::from_str(text).map_err(|_| {
            AiError::Busy(
                "The assistant's answer could not be read. This request was not counted; try again."
                    .into(),
            )
        })?;
        Self::from_json(&value)
    }

    /// Reads the console's `{ task, cached?, result, quota }`. Blocks this
    /// app can't read are skipped, not fatal.
    pub fn from_json(value: &Value) -> Result<Self, AiError> {
        let Some(result) = value.get("result").filter(|result| result.is_object()) else {
            return Err(AiError::Busy(
                "The assistant's answer could not be read. This request was not counted; try again."
                    .into(),
            ));
        };
        let raw_blocks = result
            .get("blocks")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let total = raw_blocks.len();
        let blocks: Vec<AiBlock> = raw_blocks
            .into_iter()
            .filter_map(|block| serde_json::from_value::<AiBlock>(block).ok())
            .filter(|block| block.values() > 0)
            .collect();
        let sources = result
            .get("sources")
            .and_then(Value::as_array)
            .map(|sources| {
                sources
                    .iter()
                    .filter_map(|source| SourceRef::deserialize(source).ok())
                    .collect()
            })
            .unwrap_or_default();
        let map = RegisterMap {
            found: result.get("status").and_then(Value::as_str) == Some("found"),
            skipped: total - blocks.len(),
            blocks,
            sources,
            notes: result
                .get("notes")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|notes| !notes.is_empty())
                .map(str::to_owned),
            needs_manual: result.get("needs_manual").and_then(Value::as_bool) == Some(true),
            cached: value.get("cached").and_then(Value::as_bool) == Some(true),
        };
        Ok(Self {
            map,
            quota: value
                .get("quota")
                .and_then(|quota| Quota::deserialize(quota).ok()),
        })
    }
}

/// Why a lookup gave no answer. [`AiError::message`] is what the sheet says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiError {
    /// No active subscription or Team seat: nothing was sent.
    NotEntitled,
    /// No account in this build, or nobody signed in.
    SignedOut,
    /// What was typed can't be sent (nothing was sent).
    Invalid(String),
    /// The console refused: no paid entitlement on the account.
    EntitlementRequired,
    /// The assistant is switched off for this account.
    Unavailable,
    /// This month's requests are used up.
    QuotaExceeded {
        message: String,
        /// Milliseconds since the epoch.
        resets_at: Option<i64>,
    },
    /// The console's global monthly cap is reached.
    CapacityExceeded { resets_at: Option<i64> },
    /// The model or a backend failed; the request was not counted.
    Busy(String),
    /// The console refused the input (message from the console).
    Refused(String),
    /// Voltrus could not be reached.
    Unreachable(String),
    /// AI needs the AI Plus add-on, and the free imports are used.
    AiPlusRequired,
}

impl AiError {
    pub fn message(&self) -> String {
        match self {
            Self::NotEntitled | Self::EntitlementRequired => {
                "AI register mapping needs an active Voltrus Tools Pro subscription or Team seat."
                    .into()
            }
            Self::SignedOut => "Sign in with Voltrus to use AI register mapping.".into(),
            Self::Invalid(message) | Self::Refused(message) | Self::Busy(message) => {
                message.clone()
            }
            Self::Unavailable => "AI register mapping is not available right now.".into(),
            Self::QuotaExceeded { message, resets_at } => {
                let mut text = format!("{}.", capitalise(message.trim_end_matches('.')));
                if let Some(at) = resets_at {
                    text.push_str(&format!(" It resets {}.", reset_date(*at)));
                }
                text
            }
            Self::CapacityExceeded { resets_at } => {
                let when = resets_at.map_or("on the 1st".to_owned(), reset_date);
                format!("The assistant is at its capacity for this month. It is back {when}.")
            }
            Self::Unreachable(_) => {
                "Voltrus could not be reached. Check the connection and try again.".into()
            }
            Self::AiPlusRequired => "Reading manuals with AI needs AI Plus (Settings › AI Plus). \
                 Your 3 free AI imports are used."
                .into(),
        }
    }

    /// The console's refusal, as the app explains it.
    pub fn from_refusal(status: u16, code: &str, message: &str, quota: Option<&Value>) -> Self {
        let resets_at = quota
            .and_then(|quota| quota.get("resets_at"))
            .and_then(Value::as_i64);
        match code {
            "not_signed_in" | "invalid_token" => Self::SignedOut,
            "entitlement_required" => Self::EntitlementRequired,
            "ai_plus_required" => Self::AiPlusRequired,
            "too_many_pages" => Self::Refused(
                "That PDF has too many pages to read at once. Drop just the register-table pages."
                    .into(),
            ),
            "unreadable_pdf" => Self::Refused("That PDF can't be read.".into()),
            "no_registers" => Self::Refused("No register table was found in that document.".into()),
            "cap_exceeded" | "global_cap" => Self::CapacityExceeded { resets_at },
            "ai_unavailable" if status == 403 => Self::Unavailable,
            "ai_unavailable" => Self::Busy(
                "The assistant is not reachable right now. This request was not counted; try again in a moment."
                    .into(),
            ),
            "quota_exceeded" => Self::QuotaExceeded {
                message: if message.is_empty() {
                    "You have used this month's assistant requests".into()
                } else {
                    message.to_owned()
                },
                resets_at,
            },
            "capacity_exceeded" => Self::CapacityExceeded { resets_at },
            "invalid_model_output" => Self::Busy(
                "The assistant did not give a usable answer. This request was not counted; try again."
                    .into(),
            ),
            "search_unavailable" => Self::Busy(
                "Searching for the manual is not available right now. Paste the register table instead."
                    .into(),
            ),
            "too_large" => Self::Refused("That is too much text to send. Paste less of the manual.".into()),
            "network" => Self::Unreachable(message.to_owned()),
            "invalid_request" if !message.is_empty() => Self::Refused(capitalise(message)),
            _ => Self::Busy(if message.is_empty() {
                "Something went wrong. This request was not counted.".into()
            } else {
                capitalise(message)
            }),
        }
    }
}

impl std::fmt::Display for AiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message())
    }
}

fn capitalise(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// "Jan 1" for a time in milliseconds since the epoch (UTC).
pub fn reset_date(ms: i64) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    // Howard Hinnant's civil_from_days.
    let days = ms.div_euclid(86_400_000);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let name = usize::try_from(month - 1)
        .ok()
        .and_then(|index| MONTHS.get(index))
        .copied()
        .unwrap_or("?");
    format!("{name} {day}")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// The console's answer for supplied manual text, as its docs and tests
    /// describe it (voltrus-console docs/connect-ai.md, register_map_lookup).
    const FIXTURE: &str = include_str!("../fixtures/ai-register-map.json");

    #[test]
    fn requests_are_trimmed_and_send_only_what_was_typed() {
        let request = RegisterMapRequest::new("  Schneider Electric ", " PM5560 ", "  ").unwrap();
        assert_eq!(
            serde_json::to_value(&request).unwrap(),
            json!({ "model": "PM5560", "manufacturer": "Schneider Electric" })
        );
        let request = RegisterMapRequest::new("", "PM5560", "3028 Voltage L1-N float32 V").unwrap();
        assert_eq!(
            serde_json::to_value(&request).unwrap(),
            json!({ "model": "PM5560", "source_text": "3028 Voltage L1-N float32 V" })
        );
        assert!(RegisterMapRequest::new("Acme", " x ", "").is_err());
        assert!(RegisterMapRequest::new("Acme", "M1", &"x".repeat(MAX_MANUAL_TEXT + 1)).is_err());
        assert!(RegisterMapRequest::new("Acme", "M1", &"x".repeat(MAX_MANUAL_TEXT)).is_ok());
    }

    #[test]
    fn the_fixture_reads_into_blocks_with_sources() {
        let value: Value = serde_json::from_str(FIXTURE).unwrap();
        let answer = RegisterMapAnswer::from_json(&value).unwrap();
        let map = &answer.map;
        assert!(map.found && !map.needs_manual && !map.cached);
        assert_eq!(map.skipped, 1, "the int64 block is not readable here");
        assert_eq!(map.blocks.len(), 4);
        let voltage = &map.blocks[0];
        assert_eq!(voltage.name, "Voltage L1-N");
        assert_eq!(
            (voltage.area, voltage.address, voltage.quantity),
            (AiArea::Holding, 3027, 6)
        );
        assert_eq!(voltage.data_type, AiType::Float32);
        assert_eq!(voltage.values(), 3);
        assert_eq!(voltage.documented_address.as_deref(), Some("3028"));
        assert_eq!(voltage.confidence, Confidence::High);
        let source = voltage.source.as_ref().unwrap();
        assert_eq!(source.origin, "user");
        assert_eq!(source.quote, "3028 Voltage L1-N float32 V");
        assert_eq!(source.label(), "Your manual text, page 4");
        let frequency = &map.blocks[1];
        assert_eq!(frequency.scale, Some(0.01));
        assert_eq!(frequency.unit.as_deref(), Some("Hz"));
        assert_eq!(frequency.word_order, AiWordOrder::Big);
        assert_eq!(map.blocks[2].word_order, AiWordOrder::Little);
        assert_eq!(map.blocks[3].area, AiArea::Coil);
        assert_eq!(map.blocks[3].values(), 4);
        assert_eq!(
            map.sources,
            vec![SourceRef {
                title: "Supplied by you".into(),
                url: None,
                vendor: false
            }]
        );
        assert_eq!(map.notes.as_deref(), Some("Table is 1-based."));
        let quota = answer.quota.unwrap();
        assert_eq!((quota.text.used, quota.text.remaining), (1, 299));
        assert_eq!(
            quota.line(),
            "299 of 300 requests left this month, resets Jan 1."
        );
    }

    #[test]
    fn a_web_answer_names_its_page() {
        let value = json!({
            "task": "register_map_lookup",
            "cached": true,
            "result": {
                "status": "found",
                "blocks": [{
                    "name": "Active power", "area": "input", "address": 52, "quantity": 2,
                    "type": "float32", "word_order": "big", "unit": "kW", "confidence": "medium",
                    "source": { "origin": "web", "title": "PM5560 manual", "vendor": true,
                        "url": "https://www.se.com/doc", "page": 12, "quote": "Active power kW" }
                }],
                "sources": [{ "title": "PM5560 manual", "url": "https://www.se.com/doc", "vendor": true }]
            },
            "quota": { "period": "2026-12", "resets_at": 1_798_761_600_000_i64,
                "text": { "used": 3, "limit": 300, "remaining": 297 },
                "image": { "used": 0, "limit": 30, "remaining": 30 } }
        });
        let answer = RegisterMapAnswer::from_json(&value).unwrap();
        assert!(answer.map.cached);
        let source = answer.map.blocks[0].source.as_ref().unwrap();
        assert_eq!(source.label(), "PM5560 manual, page 12");
        assert_eq!(source.url.as_deref(), Some("https://www.se.com/doc"));
    }

    #[test]
    fn needs_manual_is_an_answer_not_an_error() {
        let value = json!({
            "task": "register_map_lookup",
            "result": { "status": "no_source", "blocks": [], "sources": [], "needs_manual": true,
                "notes": "No register map is stored for this model yet. Paste the register table from the manual." },
            "quota": { "period": "2026-12", "resets_at": 1_798_761_600_000_i64,
                "text": { "used": 0, "limit": 300, "remaining": 300 },
                "image": { "used": 0, "limit": 30, "remaining": 30 } }
        });
        let map = RegisterMapAnswer::from_json(&value).unwrap().map;
        assert!(map.needs_manual && !map.found && map.blocks.is_empty());
        assert!(map.notes.unwrap().starts_with("No register map"));
        assert!(RegisterMapAnswer::from_json(&json!({ "task": "x" })).is_err());
    }

    #[test]
    fn refusals_explain_themselves() {
        let quota = json!({ "resets_at": 1_798_761_600_000_i64 });
        let full = AiError::from_refusal(
            429,
            "quota_exceeded",
            "monthly text request limit reached",
            Some(&quota),
        );
        assert_eq!(
            full.message(),
            "Monthly text request limit reached. It resets Jan 1."
        );
        assert_eq!(
            AiError::from_refusal(429, "capacity_exceeded", "x", Some(&quota)).message(),
            "The assistant is at its capacity for this month. It is back Jan 1."
        );
        assert_eq!(
            AiError::from_refusal(403, "ai_unavailable", "", None),
            AiError::Unavailable
        );
        assert!(matches!(
            AiError::from_refusal(503, "ai_unavailable", "", None),
            AiError::Busy(_)
        ));
        assert_eq!(
            AiError::from_refusal(402, "entitlement_required", "", None),
            AiError::EntitlementRequired
        );
        assert_eq!(
            AiError::from_refusal(401, "invalid_token", "", None),
            AiError::SignedOut
        );
        assert!(matches!(
            AiError::from_refusal(0, "network", "refused", None),
            AiError::Unreachable(_)
        ));
        assert_eq!(
            AiError::from_refusal(400, "invalid_request", "model is required", None),
            AiError::Refused("Model is required".into())
        );
    }

    #[test]
    fn status_reads_the_flag_entitlement_and_quota() {
        assert_eq!(
            AiStatus::from_json(&json!({ "enabled": false })),
            AiStatus {
                capacity: true,
                ..AiStatus::default()
            }
        );
        let status = AiStatus::from_json(&json!({
            "enabled": true, "entitled": true,
            "quota": { "period": "2026-12", "resets_at": 1_798_761_600_000_i64,
                "text": { "used": 300, "limit": 300, "remaining": 0 }, "image": {} },
            "capacity": { "available": false, "text": false, "image": true, "resets_at": 1 }
        }));
        assert!(status.enabled && status.entitled && !status.capacity);
        assert_eq!(status.quota.unwrap().text.remaining, 0);
    }

    #[test]
    fn status_reads_the_plan() {
        let status = AiStatus::from_json(&json!({
            "enabled": true, "entitled": false, "plan_mode": "addon", "ai_plus": false,
            "grandfathered": false, "free_imports": { "used": 1, "limit": 3, "left": 2 }
        }));
        assert_eq!((status.free_left, status.free_limit), (Some(2), Some(3)));
        assert!(status.may_extract());
        let used = AiStatus::from_json(&json!({
            "enabled": true, "knowledge": { "plan_mode": "addon", "free_imports": 0 }
        }));
        assert_eq!(used.plan_mode.as_deref(), Some("addon"));
        assert!(!used.may_extract());
        assert_eq!(
            AiError::from_refusal(402, "ai_plus_required", "", None),
            AiError::AiPlusRequired
        );
    }

    #[test]
    fn reset_dates_are_utc_month_days() {
        assert_eq!(reset_date(1_798_761_600_000), "Jan 1"); // 2027-01-01
        assert_eq!(reset_date(1_764_547_200_000), "Dec 1"); // 2025-12-01
        assert_eq!(reset_date(951_782_400_000), "Feb 29"); // 2000-02-29
    }
}

#[cfg(test)]
#[cfg(feature = "connect")]
mod account_tests {
    use mt_connect_core::testutil::{MockServer, json};
    use serde_json::json;

    use super::*;
    use crate::account::Account;
    use crate::{AccountEntitlement, Entitlements, Pro, ProSource};

    const NOW: i64 = 1_780_000_000;
    const MAP: &str = "/api/connect/ai/register-map";

    fn subscribed() -> Entitlements {
        Entitlements {
            account: AccountEntitlement {
                pro: Some(Pro {
                    expires_at: Some(NOW + 86_400),
                    source: ProSource::Console,
                }),
                ..AccountEntitlement::default()
            },
            ..Entitlements::default()
        }
    }

    fn setup(
        handler: impl Fn(&mt_connect_core::testutil::Req) -> mt_connect_core::testutil::Reply
        + Send
        + Sync
        + 'static,
    ) -> (tokio::runtime::Runtime, MockServer, Account) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let server = rt.block_on(MockServer::start(handler));
        let account = Account::signed_in_for_test(&server.base);
        (rt, server, account)
    }

    fn request() -> RegisterMapRequest {
        RegisterMapRequest::new("Schneider", "PM5560", "3028 Voltage L1-N float32 V").unwrap()
    }

    #[test]
    fn without_cloud_services_nothing_reaches_the_server() {
        let (_rt, server, account) = setup(|_| {
            json(
                200,
                serde_json::from_str(include_str!("../fixtures/ai-register-map.json")).unwrap(),
            )
        });
        let lapsed = Entitlements {
            account: AccountEntitlement {
                pro: Some(Pro {
                    expires_at: Some(NOW - 30 * 86_400),
                    source: ProSource::Console,
                }),
                ..AccountEntitlement::default()
            },
            ..Entitlements::default()
        };
        let cases = [
            ("Community", Entitlements::default()),
            (
                "trial",
                Entitlements {
                    trial_started: Some(NOW - 86_400),
                    ..Entitlements::default()
                },
            ),
            (
                "old unlock",
                Entitlements {
                    unlocked: true,
                    ..Entitlements::default()
                },
            ),
            (
                "fallback licence",
                Entitlements {
                    account: AccountEntitlement {
                        fallback_cutoff: Some(NOW),
                        ..AccountEntitlement::default()
                    },
                    ..Entitlements::default()
                },
            ),
            ("lapsed subscription", lapsed),
        ];
        for (name, entitlements) in cases {
            assert_eq!(
                account.register_map(&entitlements, NOW, &request()),
                Err(AiError::NotEntitled),
                "{name}"
            );
            assert_eq!(
                account.ai_status(&entitlements, NOW),
                Err(AiError::NotEntitled),
                "{name}"
            );
        }
        assert!(server.requests.lock().is_empty(), "no request at all");
    }

    #[test]
    fn a_subscriber_sends_only_the_device_and_the_manual_text() {
        let (_rt, server, account) = setup(|r| match r.path.as_str() {
            MAP => json(
                200,
                serde_json::from_str(include_str!("../fixtures/ai-register-map.json")).unwrap(),
            ),
            _ => json(404, json!({ "error": "not_found" })),
        });
        let answer = account
            .register_map(&subscribed(), NOW, &request())
            .unwrap();
        assert_eq!(answer.map.blocks.len(), 4);
        assert_eq!(answer.quota.unwrap().text.remaining, 299);
        let sent = server.requests.lock()[0].clone();
        assert_eq!(sent.method, "POST");
        assert_eq!(sent.authorization.as_deref(), Some("Bearer a1"));
        assert_eq!(
            sent.json(),
            json!({ "model": "PM5560", "manufacturer": "Schneider", "source_text": "3028 Voltage L1-N float32 V" })
        );
    }

    #[test]
    fn quota_and_switched_off_answers_are_explained() {
        let (_rt, _server, account) = setup(|r| match r.path.as_str() {
            MAP => json(
                429,
                json!({
                    "error": "quota_exceeded",
                    "message": "monthly text request limit reached",
                    "quota": { "period": "2026-12", "resets_at": 1_798_761_600_000_i64,
                        "text": { "used": 300, "limit": 300, "remaining": 0 },
                        "image": { "used": 0, "limit": 30, "remaining": 30 } }
                }),
            ),
            _ => json(200, json!({ "enabled": false })),
        });
        let err = account
            .register_map(&subscribed(), NOW, &request())
            .unwrap_err();
        assert_eq!(
            err,
            AiError::QuotaExceeded {
                message: "monthly text request limit reached".into(),
                resets_at: Some(1_798_761_600_000)
            }
        );
        assert_eq!(
            err.message(),
            "Monthly text request limit reached. It resets Jan 1."
        );
        let status = account.ai_status(&subscribed(), NOW).unwrap();
        assert!(!status.enabled);

        let (_rt, _server, account) = setup(|_| {
            json(
                403,
                json!({ "error": "ai_unavailable", "message": "the assistant is not enabled" }),
            )
        });
        assert_eq!(
            account.register_map(&subscribed(), NOW, &request()),
            Err(AiError::Unavailable)
        );
    }

    #[test]
    fn an_unreachable_console_is_a_quiet_error() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let base = rt.block_on(mt_connect_core::testutil::dead_base());
        let account = Account::signed_in_for_test(&base);
        assert!(matches!(
            account.register_map(&subscribed(), NOW, &request()),
            Err(AiError::Unreachable(_))
        ));
    }
}
