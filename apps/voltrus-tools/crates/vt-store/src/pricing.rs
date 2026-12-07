//! Pro's prices for the direct download, from the console, never built in.
//!
//! `GET https://console.voltrus.id/api/public/products` (public, read-only)
//! lists every product; Pro is `voltrusConnectMonthly` and
//! `voltrusConnectYearly`, Team is a `voltrusConnectTeam…` product (a pack of
//! seats, or a price per seat with a minimum). Each has `price` (USD),
//! usually `idrPrice` (rupiah) and `recurring` (`month` or `year`). A price
//! change in the console (the rupiah prices rising, a new Team plan) shows up
//! with no app update.
//!
//! The last good answer is cached beside `licence.json`
//! ([`CACHE_FILE`]). Offline with no cache the plans are shown without a
//! number, with a link to [`PLANS_URL`]; never a number from an old build.
//!
//! App Store builds take StoreKit's `displayPrice` instead (Apple's local
//! currency and price tiers); they don't call this.

use std::fs;
use std::io::{self, Write as _};
use std::path::Path;

use serde::Deserialize;

use crate::Prices;

/// The console's public product list.
pub const PRODUCTS_URL: &str = "https://console.voltrus.id/api/public/products";
/// The pricing page ("See plans").
pub const PLANS_URL: &str = "https://voltrus.id/pricing/";
/// The cached answer, beside `licence.json`.
pub const CACHE_FILE: &str = "pricing.json";

const MONTHLY: &str = "voltrusConnectMonthly";
const YEARLY: &str = "voltrusConnectYearly";
const TEAM_PREFIX: &str = "voltrusConnectTeam";

/// One plan's price as the console lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct PlanPrice {
    /// US dollars.
    pub usd: Option<f64>,
    /// Rupiah.
    pub idr: Option<i64>,
    /// `month` or `year`.
    pub interval: Option<String>,
    /// A pack's seats (`seats`), e.g. 5.
    pub seats: Option<u32>,
    /// The fewest seats a per-seat plan sells (`minSeats`).
    pub min_seats: Option<u32>,
    /// Priced per seat (`perSeat`, or implied by `minSeats`).
    pub per_seat: bool,
}

/// Pro's plans, from the console.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Plans {
    pub monthly: Option<PlanPrice>,
    pub yearly: Option<PlanPrice>,
    pub team: Option<PlanPrice>,
}

#[derive(Deserialize)]
struct Answer {
    products: Vec<Product>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Product {
    key: String,
    #[serde(default)]
    price: Option<f64>,
    #[serde(default)]
    idr_price: Option<f64>,
    #[serde(default)]
    recurring: Option<String>,
    #[serde(default)]
    seats: Option<u32>,
    #[serde(default, alias = "min_seats")]
    min_seats: Option<u32>,
    #[serde(default, alias = "per_seat")]
    per_seat: Option<bool>,
    #[serde(default)]
    coming_soon: bool,
}

impl Product {
    fn plan(&self) -> PlanPrice {
        PlanPrice {
            usd: self.price.filter(|price| price.is_finite() && *price > 0.0),
            #[allow(clippy::cast_possible_truncation)]
            idr: self
                .idr_price
                .filter(|price| price.is_finite() && *price > 0.0)
                .map(|price| price.round() as i64),
            interval: self.recurring.clone(),
            seats: self.seats,
            min_seats: self.min_seats,
            per_seat: self.per_seat.unwrap_or(self.min_seats.is_some()),
        }
    }
}

impl Plans {
    /// Parse the console's answer. An answer without Pro's monthly or yearly
    /// plan is an error, so a broken or foreign page never replaces a good
    /// cache.
    pub fn parse(json: &str) -> Result<Self, String> {
        let answer: Answer = serde_json::from_str(json)
            .map_err(|error| format!("unreadable price list: {error}"))?;
        let live = || {
            answer
                .products
                .iter()
                .filter(|product| !product.coming_soon)
        };
        let find = |key: &str| {
            live()
                .find(|product| product.key == key)
                .map(Product::plan)
                .filter(|plan| plan.usd.is_some() || plan.idr.is_some())
        };
        // Several Team products: the per-seat one is the current offer.
        let team = live()
            .filter(|product| product.key.starts_with(TEAM_PREFIX))
            .map(Product::plan)
            .filter(|plan| plan.usd.is_some() || plan.idr.is_some())
            .max_by_key(|plan| plan.per_seat);
        let plans = Self {
            monthly: find(MONTHLY),
            yearly: find(YEARLY),
            team,
        };
        if plans.monthly.is_none() && plans.yearly.is_none() {
            return Err("the price list has no Voltrus Tools Pro plan".to_owned());
        }
        Ok(plans)
    }

    /// The prices to show.
    pub fn prices(&self) -> Prices {
        Prices {
            trial: None,
            monthly: self.monthly.as_ref().and_then(|plan| plan.display("month")),
            yearly: self.yearly.as_ref().and_then(|plan| plan.display("year")),
            team: self.team.as_ref().and_then(PlanPrice::display_team),
            ..Prices::default()
        }
    }

    /// The cached answer in `dir`, if there is a good one.
    pub fn load(dir: &Path) -> Option<Self> {
        let text = fs::read_to_string(dir.join(CACHE_FILE)).ok()?;
        Self::parse(&text).ok()
    }

    /// Cache `json` (an answer [`Plans::parse`] accepted) in `dir`: write a
    /// sibling, then rename.
    pub fn save(dir: &Path, json: &str) -> io::Result<()> {
        fs::create_dir_all(dir)?;
        let path = dir.join(CACHE_FILE);
        let staging = path.with_extension("json.saving");
        let mut file = fs::File::create(&staging)?;
        file.write_all(json.as_bytes())?;
        file.sync_all()?;
        fs::rename(&staging, path)
    }
}

impl PlanPrice {
    /// "$15/month · Rp 135.000", or one of the two.
    fn display(&self, default_interval: &str) -> Option<String> {
        let interval = self.interval.as_deref().unwrap_or(default_interval);
        let usd = self
            .usd
            .map(|usd| format!("{}/{interval}", format_usd(usd)));
        let idr = self.idr.map(format_idr);
        match (usd, idr) {
            (Some(usd), Some(idr)) => Some(format!("{usd} · {idr}")),
            (Some(usd), None) => Some(usd),
            (None, Some(idr)) => Some(format!("{idr}/{interval}")),
            (None, None) => None,
        }
    }

    /// "$179/seat/year, at least 2 seats" or "$599/year for 5 seats".
    fn display_team(&self) -> Option<String> {
        let interval = self.interval.as_deref().unwrap_or("year");
        let price = match (self.usd, self.idr) {
            (Some(usd), _) => format_usd(usd),
            (None, Some(idr)) => format_idr(idr),
            (None, None) => return None,
        };
        Some(if self.per_seat {
            match self.min_seats {
                Some(min) if min > 1 => format!("{price}/seat/{interval}, at least {min} seats"),
                _ => format!("{price}/seat/{interval}"),
            }
        } else {
            match self.seats {
                Some(seats) => format!("{price}/{interval} for {seats} seats"),
                None => format!("{price}/{interval}"),
            }
        })
    }
}

/// "$7", "$7.50".
pub fn format_usd(usd: f64) -> String {
    let cents = (usd * 100.0).round();
    if cents % 100.0 == 0.0 {
        format!("${:.0}", cents / 100.0)
    } else {
        format!("${:.2}", cents / 100.0)
    }
}

/// "Rp 135.000", "Rp 9.990.000".
pub fn format_idr(idr: i64) -> String {
    let digits = idr.unsigned_abs().to_string();
    let mut grouped = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push('.');
        }
        grouped.push(digit);
    }
    let sign = if idr < 0 { "-" } else { "" };
    format!("Rp {sign}{grouped}")
}

/// Fetch the console's price list (blocking; call off the UI thread). Only
/// the direct download asks; other builds get an error.
pub fn fetch() -> Result<String, String> {
    #[cfg(feature = "license")]
    {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| error.to_string())?;
        runtime.block_on(async {
            let client = reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(15))
                .user_agent(concat!("VoltrusTools/", env!("CARGO_PKG_VERSION")))
                .build()
                .map_err(|error| error.to_string())?;
            let response = client
                .get(PRODUCTS_URL)
                .send()
                .await
                .map_err(|error| error.to_string())?;
            if !response.status().is_success() {
                return Err(format!("the price list answered {}", response.status()));
            }
            response.text().await.map_err(|error| error.to_string())
        })
    }
    #[cfg(not(feature = "license"))]
    {
        Err("This build doesn't read prices from Voltrus.".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shape of the console's answer (trimmed), with made-up prices.
    const LIVE: &str = r#"{"products":[
        {"key":"voltrusTools","price":59.5,"category":"industrial"},
        {"key":"mactoolsPro","price":40,"recurring":"year","comingSoon":true},
        {"key":"voltrusConnectMonthly","price":15,"idrPrice":135000,"recurring":"month","category":"connect"},
        {"key":"voltrusConnectYearly","price":129,"idrPrice":1150000,"recurring":"year","category":"connect"},
        {"key":"voltrusConnectTeam5","price":599,"idrPrice":9990000,"seats":5,"recurring":"year","category":"connect"}
      ],"generated_at":"2026-12-04T00:00:00Z"}"#;

    #[test]
    fn the_console_answer_parses_into_pro_plans() {
        let plans = Plans::parse(LIVE).unwrap();
        let prices = plans.prices();
        assert_eq!(prices.monthly.as_deref(), Some("$15/month · Rp 135.000"));
        assert_eq!(prices.yearly.as_deref(), Some("$129/year · Rp 1.150.000"));
        assert_eq!(prices.team.as_deref(), Some("$599/year for 5 seats"));
        assert_eq!(prices.trial, None);
    }

    #[test]
    fn a_price_change_on_the_server_shows_without_an_app_update() {
        let raised = LIVE
            .replace("135000", "150000")
            .replace(r#""price":129,"#, r#""price":139,"#);
        let prices = Plans::parse(&raised).unwrap().prices();
        assert_eq!(prices.monthly.as_deref(), Some("$15/month · Rp 150.000"));
        assert_eq!(prices.yearly.as_deref(), Some("$139/year · Rp 1.150.000"));
    }

    #[test]
    fn a_per_seat_team_plan_wins_and_shows_its_minimum() {
        let with_seats = LIVE.replace(
            r#"],"generated_at""#,
            r#",{"key":"voltrusConnectTeamSeat","price":179,"idrPrice":1600000,"minSeats":2,"recurring":"year"}],"generated_at""#,
        );
        let prices = Plans::parse(&with_seats).unwrap().prices();
        assert_eq!(
            prices.team.as_deref(),
            Some("$179/seat/year, at least 2 seats")
        );
        // perSeat without a minimum.
        let per_seat = LIVE.replace(r#""seats":5,"#, r#""perSeat":true,"#);
        assert_eq!(
            Plans::parse(&per_seat).unwrap().prices().team.as_deref(),
            Some("$599/seat/year")
        );
    }

    #[test]
    fn missing_fields_degrade_without_inventing_numbers() {
        let usd_only = r#"{"products":[{"key":"voltrusConnectYearly","price":129.5}]}"#;
        let prices = Plans::parse(usd_only).unwrap().prices();
        assert_eq!(prices.yearly.as_deref(), Some("$129.50/year"));
        assert_eq!(prices.monthly, None);
        assert_eq!(prices.team, None);
        let idr_only = r#"{"products":[{"key":"voltrusConnectMonthly","idrPrice":135000,"recurring":"month"}]}"#;
        assert_eq!(
            Plans::parse(idr_only).unwrap().prices().monthly.as_deref(),
            Some("Rp 135.000/month")
        );
    }

    #[test]
    fn answers_without_pro_are_refused() {
        for bad in [
            "",
            "<html>",
            "{}",
            r#"{"products":[]}"#,
            r#"{"products":[{"key":"voltrusTools","price":59.5}]}"#,
            r#"{"products":[{"key":"voltrusConnectMonthly","comingSoon":true,"price":15}]}"#,
            r#"{"products":[{"key":"voltrusConnectMonthly","price":0}]}"#,
        ] {
            assert!(Plans::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_cache_keeps_the_last_good_answer() {
        let dir = tempfile::tempdir().unwrap();
        // Nothing cached: no prices, so the plans show without a number.
        assert_eq!(Plans::load(dir.path()), None);
        assert_eq!(
            Plans::load(dir.path())
                .map(|plans| plans.prices())
                .unwrap_or_default(),
            Prices::default()
        );
        Plans::save(dir.path(), LIVE).unwrap();
        assert_eq!(Plans::load(dir.path()), Plans::parse(LIVE).ok());
        // A damaged file reads as no cache, not as wrong prices.
        fs::write(dir.path().join(CACHE_FILE), "{ not json").unwrap();
        assert_eq!(Plans::load(dir.path()), None);
    }

    #[test]
    fn prices_format_like_the_pricing_page() {
        assert_eq!(format_usd(7.0), "$7");
        assert_eq!(format_usd(7.5), "$7.50");
        assert_eq!(format_usd(180.0), "$180");
        assert_eq!(format_idr(135_000), "Rp 135.000");
        assert_eq!(format_idr(9_990_000), "Rp 9.990.000");
        assert_eq!(format_idr(500), "Rp 500");
    }

    #[test]
    fn only_the_direct_download_fetches() {
        if !cfg!(feature = "license") {
            assert!(fetch().is_err());
        }
    }
}
