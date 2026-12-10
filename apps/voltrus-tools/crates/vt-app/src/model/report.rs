//! Exporting the watch list, or one session's capture, as CSV or as a
//! self-contained HTML report (`vt_app_core::report`).

use std::path::{Path, PathBuf};

use gpui::Context;
use vt_app_core::ConnectionId;
use vt_app_core::report::{self, Report, Sample, Series};

use super::AppModel;
use super::watch::now;

/// What to export.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Every row of the watch list, with the changes each saw.
    WatchList,
    /// Every point of a connection's session, with its trend history (up to
    /// the last 15 minutes).
    Capture(ConnectionId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Csv,
    Html,
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Html => "html",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Csv => "CSV",
            Self::Html => "report (HTML)",
        }
    }
}

/// This computer's offset from UTC now, in seconds.
fn utc_offset_s() -> i32 {
    chrono::Local::now().offset().local_minus_utc()
}

fn generator() -> String {
    concat!("Voltrus Tools ", env!("CARGO_PKG_VERSION")).to_owned()
}

impl AppModel {
    /// The watch list as a report at `now_ms`.
    pub fn watch_report(&self, now_ms: u64) -> Report {
        let rows = crate::views::watch::rows(self, now_ms);
        let series = self
            .workspace
            .watch
            .entries
            .iter()
            .zip(rows)
            .map(|(entry, row)| {
                let saved = self.workspace.connection(entry.connection);
                let samples = self
                    .watch
                    .tracks
                    .get(&entry.id)
                    .map(|track| {
                        track
                            .samples
                            .iter()
                            .map(|sample| Sample {
                                at_ms: sample.at_ms,
                                value: sample.value,
                                good: sample.good,
                                text: sample.text.clone(),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                Series {
                    device: row.device.clone(),
                    endpoint: saved.map(|saved| saved.spec.endpoint()).unwrap_or_default(),
                    protocol: saved
                        .map(|saved| saved.spec.protocol().name().to_owned())
                        .unwrap_or_default(),
                    point: entry.name.clone(),
                    address: entry.address.clone(),
                    unit: row.unit.clone(),
                    status: row.status_text(),
                    samples,
                }
            })
            .collect();
        Report {
            title: "Watch list report".into(),
            subtitle: format!(
                "{} points pinned from {} connections · stale after {} s without an update",
                self.workspace.watch.len(),
                {
                    let mut connections: Vec<ConnectionId> = self
                        .workspace
                        .watch
                        .entries
                        .iter()
                        .map(|entry| entry.connection)
                        .collect();
                    connections.sort_unstable();
                    connections.dedup();
                    connections.len()
                },
                self.workspace.watch.stale_after_s
            ) + &self
                .demo_fault_label()
                .map(|fault| format!(" · {fault}"))
                .unwrap_or_default(),
            generated_ms: now_ms,
            utc_offset_s: utc_offset_s(),
            generator: generator(),
            series,
        }
    }

    /// A session's points and their trend history as a report.
    pub fn capture_report(&self, connection: ConnectionId, now_ms: u64) -> Option<Report> {
        let saved = self.workspace.connection(connection)?;
        let live = self.live.get(&connection)?;
        let endpoint = saved.spec.endpoint();
        let protocol = saved.spec.protocol().name().to_owned();
        let series = live
            .points
            .iter()
            .map(|info| {
                let samples = live
                    .history(info.id)
                    .map(|history| {
                        history
                            .between(f64::NEG_INFINITY, f64::INFINITY)
                            .into_iter()
                            .map(|(at, value)| {
                                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                                let at_ms = at.max(0.0) as u64;
                                Sample {
                                    at_ms,
                                    value,
                                    good: value.is_finite(),
                                    text: None,
                                }
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let (_, reading) = live.point(info.id).unzip();
                let status = match reading {
                    Some(reading) if reading.quality == vt_protocol::Quality::Good => "Good",
                    Some(_) => "Bad",
                    None => "",
                };
                Series {
                    device: saved.name.clone(),
                    endpoint: endpoint.clone(),
                    protocol: protocol.clone(),
                    point: info.name.clone(),
                    address: info.address.clone(),
                    unit: info.unit.clone(),
                    status: status.to_owned(),
                    samples,
                }
            })
            .collect();
        Some(Report {
            title: format!("{} session capture", saved.name),
            subtitle: format!(
                "{protocol} · {endpoint} · {} points · up to the last 15 minutes of values",
                live.points.len()
            ),
            generated_ms: now_ms,
            utc_offset_s: utc_offset_s(),
            generator: generator(),
            series,
        })
    }

    fn report_of(&self, source: Source) -> Option<Report> {
        let now = now();
        match source {
            Source::WatchList => Some(self.watch_report(now)),
            Source::Capture(connection) => self.capture_report(connection, now),
        }
    }

    /// Ask where to save, then write the export there.
    pub fn export_report(&mut self, source: Source, format: Format, cx: &mut Context<Self>) {
        let stem = match source {
            Source::WatchList => {
                if self.workspace.watch.is_empty() {
                    self.show_toast("Pin points to the watch list first", true, cx);
                    return;
                }
                "watch-list".to_owned()
            }
            Source::Capture(connection) => {
                if self
                    .live
                    .get(&connection)
                    .is_none_or(|live| live.points.is_empty())
                {
                    self.show_toast("Connect first: the capture has no points yet", true, cx);
                    return;
                }
                self.workspace.connection(connection).map_or_else(
                    || "capture".to_owned(),
                    |saved| super::serial::file_stem(&saved.name),
                )
            }
        };
        let stamp = chrono::Local::now().format("%Y-%m-%d-%H%M").to_string();
        let suggested = format!("{stem} {stamp}.{}", format.extension());
        let answer = cx.prompt_for_new_path(&export_directory(), Some(suggested.as_str()));
        cx.spawn(async move |this, cx| {
            let picked = answer.await;
            let _ = this.update(cx, |model, cx| match picked {
                Ok(Ok(Some(path))) => {
                    model.export_report_to(source, format, &path, cx);
                }
                Ok(Err(error)) => {
                    model.show_toast(format!("The save panel failed: {error}"), true, cx);
                }
                Ok(Ok(None)) | Err(_) => {}
            });
        })
        .detach();
    }

    /// Write the export to `path`. Returns whether it was written.
    pub fn export_report_to(
        &mut self,
        source: Source,
        format: Format,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(report) = self.report_of(source) else {
            self.show_toast("Nothing to export", true, cx);
            return false;
        };
        let text = match format {
            Format::Csv => report::to_csv(&report),
            Format::Html => report::to_html(&report),
        };
        match std::fs::write(path, text) {
            Ok(()) => {
                let name = path.file_name().map_or_else(
                    || path.display().to_string(),
                    |name| name.to_string_lossy().into_owned(),
                );
                self.show_toast(format!("Saved {name}"), false, cx);
                true
            }
            Err(error) => {
                self.show_toast(
                    format!("Could not save {}: {error}", path.display()),
                    true,
                    cx,
                );
                false
            }
        }
    }
}

/// Where the save panel starts: Documents, else home.
pub(super) fn export_directory() -> PathBuf {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    home.as_ref()
        .map(|home| home.join("Documents"))
        .filter(|documents| documents.is_dir())
        .or(home)
        .unwrap_or_else(std::env::temp_dir)
}

/// The palette's export commands: the watch list, and the focused
/// connection's capture.
pub fn palette_entries(model: &AppModel) -> Vec<super::palette::Entry> {
    use super::palette::{Command, Entry};
    use vt_ui::Icon;
    let mut entries = Vec::new();
    if !model.workspace.watch.is_empty() {
        for format in [Format::Html, Format::Csv] {
            entries.push(Entry {
                title: format!("Export the watch list as {}…", format.name()).into(),
                detail: format!(
                    "{} points with their values over time, for mail or print",
                    model.workspace.watch.len()
                )
                .into(),
                icon: Icon::Download,
                command: Command::Export(Source::WatchList, format),
            });
        }
    }
    if let Some(connection) = model.focused_connection()
        && model
            .live
            .get(&connection)
            .is_some_and(|live| !live.points.is_empty())
        && let Some(saved) = model.workspace.connection(connection)
    {
        for format in [Format::Html, Format::Csv] {
            entries.push(Entry {
                title: format!("Export {} capture as {}…", saved.name, format.name()).into(),
                detail: "Every point with its last 15 minutes of values".into(),
                icon: Icon::Download,
                command: Command::Export(Source::Capture(connection), format),
            });
        }
    }
    entries
}
