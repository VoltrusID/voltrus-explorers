//! The demo plant's intake substation SS-01 (20 kV / 400 V) as a utility RTU sees it: breakers,
//! pump motor states, protection, analog measurements and counters. The DNP3 outstation and the
//! IEC 60870-5-104 station serve the same points, so both protocols show the same values.
//!
//! Everything comes from the plant snapshot (read-only): the pump motor breakers follow the pumps,
//! P-101B's breaker trips when the pump trips, the load, voltage and power factor are the plant's
//! electrical tags. Currents, reactive power, the 20 kV voltage and transformer temperatures are
//! derived from them; the grid frequency is a slow random walk around 50 Hz.

use std::sync::{Arc, RwLock};

use crate::plant;

/// Breakers (DNP3 binary inputs 0..; IEC 104 double points 1001..). true = closed.
pub const BREAKERS: &[(&str, &str)] = &[
    ("CB-01", "20 kV incomer"),
    ("CB-02", "TX-1 400 V main"),
    ("CB-11", "Intake pump P-101A"),
    ("CB-12", "Intake pump P-101B"),
    ("CB-21", "High-lift pump P-501A"),
    ("CB-22", "High-lift pump P-501B"),
    ("CB-23", "High-lift pump P-501C"),
];

/// Single-point indications (DNP3 binary inputs after the breakers; IEC 104 single points 1101..).
pub const SINGLES: &[&str] = &[
    "CB-12 protection trip (P-101B)",
    "TX-1 winding temperature alarm",
    "TX-1 Buchholz alarm",
    "Protection relay healthy",
    "Station in remote",
    "Backwash pump P-310 running",
    "Values from the demo plant",
];

/// Measurements (DNP3 analog inputs 0..; IEC 104 short floats 2001..): name, unit, deadband.
pub const ANALOGS: &[(&str, &str, f64)] = &[
    ("Incomer active power", "kW", 2.0),
    ("Incomer reactive power", "kvar", 2.0),
    ("Incomer power factor", "", 0.005),
    ("Incomer current", "A", 1.0),
    ("20 kV bus voltage", "kV", 0.02),
    ("400 V bus voltage", "V", 0.5),
    ("Grid frequency", "Hz", 0.005),
    ("TX-1 oil temperature", "°C", 0.2),
    ("TX-1 winding temperature", "°C", 0.2),
    ("Raw water intake flow FT-101", "m³/h", 5.0),
    ("Treated water output FT-501", "m³/h", 5.0),
    ("Distribution pressure PT-501", "bar", 0.02),
    ("Clearwell T-401 level", "%", 0.2),
    ("Free chlorine residual AT-402", "mg/L", 0.01),
    ("P-501A VFD speed", "Hz", 0.2),
];

/// Counters (DNP3 counters 0..; IEC 104 integrated totals 3001..).
pub const COUNTERS: &[(&str, &str)] = &[
    ("Energy import", "kWh"),
    ("Treated water delivered", "m³"),
    ("CB-12 trip count", ""),
    ("Seconds since the server started", "s"),
];

pub const NB: usize = BREAKERS.len();
pub const NS: usize = SINGLES.len();
pub const NA: usize = ANALOGS.len();
pub const NC: usize = COUNTERS.len();

#[derive(Clone)]
pub struct Snapshot {
    pub breakers: [bool; NB],
    pub singles: [bool; NS],
    pub analogs: [f64; NA],
    pub counters: [f64; NC],
}

/// What the model keeps between seconds.
pub struct Model {
    pub snap: Snapshot,
    water_m3: f64,
    trips: f64,
    seconds: f64,
    oil_c: f64,
    winding_c: f64,
    hz: f64,
    rng: u64,
    last_trip: bool,
}

pub type Shared = Arc<RwLock<Model>>;

pub fn shared() -> Shared {
    Arc::new(RwLock::new(Model {
        snap: Snapshot {
            breakers: [true; NB],
            singles: [false; NS],
            analogs: [0.0; NA],
            counters: [0.0; NC],
        },
        water_m3: 0.0,
        trips: 0.0,
        seconds: 0.0,
        oil_c: 48.0,
        winding_c: 58.0,
        hz: 50.0,
        rng: 0x9E37_79B9_7F4A_7C15,
        last_trip: false,
    }))
}

impl Model {
    fn noise(&mut self) -> f64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        (self.rng >> 11) as f64 / (1u64 << 52) as f64 - 1.0
    }

    /// Advance one second from the plant snapshot.
    pub fn step(&mut self, plant: &plant::Snapshot) {
        let v = |key: &str| {
            plant::index_of(key)
                .map(|i| f64::from(plant.values[i]))
                .unwrap_or(0.0)
        };
        let on = |key: &str| v(key) >= 0.5;

        let trip = on("p101b_fault");
        if trip && !self.last_trip {
            self.trips += 1.0;
        }
        self.last_trip = trip;
        self.seconds += 1.0;
        // Water delivered: m³/h integrated over a second. Energy is the plant's own meter.
        self.water_m3 += v("output_flow").max(0.0) / 3600.0;

        let kw = v("power_kw").max(0.0);
        let pf = v("power_factor").clamp(0.5, 1.0);
        let kvar = kw * (1.0 / (pf * pf) - 1.0).max(0.0).sqrt();
        let lv = v("bus_voltage").max(1.0);
        let amps = kw * 1000.0 / (3f64.sqrt() * lv * pf);
        // 20 kV side follows the 400 V bus through the transformer ratio (20 kV / 400 V, tap 0).
        let mv = lv / 400.0 * 20.0 + self.noise() * 0.01;
        // Transformer temperatures settle towards a load-dependent value (1 MVA rating).
        let load = (kw / pf / 1000.0).clamp(0.0, 1.5);
        let oil_target = 35.0 + 30.0 * load * load;
        let winding_target = oil_target + 18.0 * load * load;
        self.oil_c += (oil_target - self.oil_c) / 600.0;
        self.winding_c += (winding_target - self.winding_c) / 120.0;
        self.hz = (self.hz + self.noise() * 0.004 + (50.0 - self.hz) * 0.02).clamp(49.85, 50.15);

        let s = &mut self.snap;
        s.breakers = [
            true,
            true,
            on("p101a_run"),
            on("p101b_run") && !trip,
            on("p301a_run"),
            on("p301b_run"),
            on("p301c_run"),
        ];
        s.singles = [
            trip,
            self.winding_c > 95.0,
            false,
            true,
            true,
            on("backwash_pump_run"),
            plant.live,
        ];
        s.analogs = [
            kw,
            kvar,
            pf,
            amps,
            mv,
            lv,
            self.hz,
            self.oil_c,
            self.winding_c,
            v("intake_flow"),
            v("output_flow"),
            v("distribution_pressure"),
            v("clearwell_level"),
            v("chlorine_residual"),
            v("p301a_speed"),
        ];
        s.counters = [
            v("energy_kwh").max(0.0).floor(),
            self.water_m3.floor(),
            self.trips,
            self.seconds,
        ];
    }
}

/// Step the model once a second from the plant snapshot.
pub async fn run(plant: plant::Shared, model: Shared) {
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(1));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tick.tick().await;
        let p = plant.read().unwrap();
        model.write().unwrap().step(&p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_the_plant() {
        let plant = plant::shared();
        let model = shared();
        {
            let mut p = plant.write().unwrap();
            let set = |p: &mut plant::Snapshot, k: &str, v: f32| {
                p.values[plant::index_of(k).unwrap()] = v
            };
            set(&mut p, "power_kw", 500.0);
            set(&mut p, "power_factor", 0.9);
            set(&mut p, "bus_voltage", 400.0);
            set(&mut p, "p101b_run", 1.0);
            set(&mut p, "p101b_fault", 1.0);
            set(&mut p, "output_flow", 3600.0);
        }
        let mut m = model.write().unwrap();
        m.step(&plant.read().unwrap());
        let s = &m.snap;
        assert!(!s.breakers[3], "a tripped pump opens its breaker");
        assert!(s.singles[0]);
        assert_eq!(s.counters[2], 1.0);
        assert_eq!(s.counters[1], 1.0);
        assert!(
            (s.analogs[3] - 801.9).abs() < 1.0,
            "current {}",
            s.analogs[3]
        );
        assert!((s.analogs[4] - 20.0).abs() < 0.05);
        m.step(&plant.read().unwrap());
        assert_eq!(m.snap.counters[2], 1.0, "a trip counts once");
    }
}
