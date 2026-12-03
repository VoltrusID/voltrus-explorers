//! The snapshot queue on disk (`<state_dir>/camera-<id>/snapshots/`): one JPEG per count or refused
//! count, waiting for upload. Everything the upload needs is in the file name, so a restart picks up where
//! it left off. Uploads go oldest first. Bounded: at most `max_files` files and `max_bytes` bytes; the
//! oldest are deleted first.

use std::path::{Path, PathBuf};

pub const MAX_FILES: usize = 500;
pub const MAX_BYTES: u64 = 30 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Count,
    Refused,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Count => "count",
            Kind::Refused => "refused",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Meta {
    pub kind: Kind,
    pub ts: u64,
    pub total: u64,
    /// Parts in this count.
    pub n: u32,
    pub low_confidence: bool,
    pub uid: String,
}

impl Meta {
    fn file_name(&self) -> String {
        format!(
            "{:013}_{}_{}_{}_{}_{}.jpg",
            self.ts,
            self.kind.as_str(),
            self.total,
            self.n,
            u8::from(self.low_confidence),
            self.uid
        )
    }

    fn parse(name: &str) -> Option<Meta> {
        let stem = name.strip_suffix(".jpg")?;
        let mut it = stem.splitn(6, '_');
        let ts = it.next()?.parse().ok()?;
        let kind = match it.next()? {
            "count" => Kind::Count,
            "refused" => Kind::Refused,
            _ => return None,
        };
        let total = it.next()?.parse().ok()?;
        let n = it.next()?.parse().ok()?;
        let low_confidence = it.next()? == "1";
        let uid = it.next()?.to_string();
        Some(Meta {
            kind,
            ts,
            total,
            n,
            low_confidence,
            uid,
        })
    }

    /// The query string of `POST /line/api/camera/snapshot`.
    pub fn query(&self) -> String {
        format!(
            "kind={}&ts={}&total={}&n={}&uid={}&low_confidence={}",
            self.kind.as_str(),
            self.ts,
            self.total,
            self.n,
            self.uid,
            u8::from(self.low_confidence)
        )
    }
}

#[derive(Debug, Clone)]
pub struct Queue {
    dir: PathBuf,
    max_files: usize,
    max_bytes: u64,
}

impl Queue {
    pub fn new(dir: PathBuf) -> Self {
        Self::with_limits(dir, MAX_FILES, MAX_BYTES)
    }

    pub fn with_limits(dir: PathBuf, max_files: usize, max_bytes: u64) -> Self {
        Self {
            dir,
            max_files,
            max_bytes,
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Queued snapshots, oldest first, with their sizes.
    pub fn list(&self) -> Vec<(PathBuf, Meta, u64)> {
        let Ok(rd) = std::fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut v: Vec<(PathBuf, Meta, u64)> = rd
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                let meta = Meta::parse(&name)?;
                let size = e.metadata().ok()?.len();
                Some((e.path(), meta, size))
            })
            .collect();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    }

    pub fn push(&self, meta: &Meta, jpeg: &[u8]) -> anyhow::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let name = meta.file_name();
        let tmp = self.dir.join(format!("{name}.tmp"));
        std::fs::write(&tmp, jpeg)?;
        std::fs::rename(&tmp, self.dir.join(name))?;
        self.enforce();
        Ok(())
    }

    /// Deletes the oldest files until both limits hold; returns how many were deleted.
    pub fn enforce(&self) -> usize {
        let list = self.list();
        let mut files = list.len();
        let mut bytes: u64 = list.iter().map(|x| x.2).sum();
        let mut deleted = 0;
        for (path, _, size) in list {
            if files <= self.max_files && bytes <= self.max_bytes {
                break;
            }
            if std::fs::remove_file(&path).is_ok() {
                deleted += 1;
            }
            files -= 1;
            bytes = bytes.saturating_sub(size);
        }
        if deleted > 0 {
            tracing::warn!(
                "snapshot queue full: {deleted} oldest snapshot(s) deleted without upload"
            );
        }
        deleted
    }

    pub fn oldest(&self) -> Option<(PathBuf, Meta)> {
        self.list().into_iter().next().map(|(p, m, _)| (p, m))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(ts: u64) -> Meta {
        Meta {
            kind: if ts.is_multiple_of(2) {
                Kind::Count
            } else {
                Kind::Refused
            },
            ts,
            total: ts * 10,
            n: 1,
            low_confidence: ts == 3,
            uid: format!("cam-c_1-ab-s{ts}"),
        }
    }

    #[test]
    fn names_round_trip_and_the_queue_is_bounded() {
        let m = meta(3);
        assert_eq!(Meta::parse(&m.file_name()), Some(m.clone()));
        assert_eq!(
            m.query(),
            "kind=refused&ts=3&total=30&n=1&uid=cam-c_1-ab-s3&low_confidence=1"
        );

        let dir = std::env::temp_dir().join(format!("oee-edge-snaps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // At most 4 files and 350 bytes (100 bytes each).
        let q = Queue::with_limits(dir.clone(), 4, 350);
        for ts in 1..=3 {
            q.push(&meta(ts), &[0u8; 100]).unwrap();
        }
        assert_eq!(q.list().len(), 3);
        q.push(&meta(4), &[0u8; 100]).unwrap(); // 400 bytes > 350: the oldest goes
        let ts: Vec<u64> = q.list().iter().map(|x| x.1.ts).collect();
        assert_eq!(ts, vec![2, 3, 4]);
        let q = Queue::with_limits(dir.clone(), 2, 10_000);
        q.push(&meta(5), &[0u8; 10]).unwrap();
        let ts: Vec<u64> = q.list().iter().map(|x| x.1.ts).collect();
        assert_eq!(ts, vec![4, 5]);
        assert_eq!(q.oldest().unwrap().1.ts, 4);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
