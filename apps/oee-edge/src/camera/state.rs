//! What a camera keeps across restarts, in `<state_dir>/camera-<id>/state.json`: the running total, the
//! setup revision and the moved-detector reference taken for it. Written atomically (temporary file,
//! fsync, rename) before an event with a new total goes to the outbox, so a restart never sends a lower
//! total (which OEE Line would read as a counter reset and count twice).

use super::health::Thumb;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CameraState {
    pub total: u64,
    #[serde(default)]
    pub config_rev: Option<i64>,
    /// Edge thumbnail of the whole frame taken after learning, for this `config_rev`.
    #[serde(default)]
    pub reference: Option<Thumb>,
    /// Unix milliseconds of the last write.
    #[serde(default)]
    pub updated_at: u64,
}

/// `<state_dir>/camera-<id>`, with the id reduced to safe file-name characters.
pub fn camera_dir(state_dir: &Path, camera_id: &str) -> PathBuf {
    let safe: String = camera_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    state_dir.join(format!("camera-{safe}"))
}

impl CameraState {
    /// The saved state, or a fresh one when there is none. A damaged file is an error: starting from 0
    /// would send a lower total.
    pub fn load(dir: &Path) -> anyhow::Result<Self> {
        let path = dir.join("state.json");
        match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|e| anyhow::anyhow!("{}: {e}; fix or remove it", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(anyhow::anyhow!("{}: {e}", path.display())),
        }
    }

    pub fn save(&self, dir: &Path) -> anyhow::Result<()> {
        std::fs::create_dir_all(dir)?;
        let tmp = dir.join("state.json.tmp");
        {
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(&serde_json::to_vec(self)?)?;
            f.sync_all()?;
        }
        std::fs::rename(&tmp, dir.join("state.json"))?;
        // Make the rename itself durable.
        if let Ok(d) = std::fs::File::open(dir) {
            let _ = d.sync_all();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_missing_file() {
        let dir = std::env::temp_dir().join(format!("oee-edge-state-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cam = camera_dir(&dir, "c/1");
        assert!(cam.ends_with("camera-c_1"));
        assert_eq!(CameraState::load(&cam).unwrap(), CameraState::default());
        let s = CameraState {
            total: 1234,
            config_rev: Some(3),
            reference: Some(Thumb {
                w: 2,
                h: 1,
                data: vec![1, 2],
            }),
            updated_at: 5,
        };
        s.save(&cam).unwrap();
        assert_eq!(CameraState::load(&cam).unwrap(), s);
        std::fs::write(cam.join("state.json"), b"{broken").unwrap();
        assert!(CameraState::load(&cam).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
