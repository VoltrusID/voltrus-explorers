//! The drawing I/O list sheet (`docs/drawings.md`): a PLC I/O list read from electrical
//! drawings (EPLAN, AutoCAD Electrical, QElectroTech, AutomationML, Siemens PLC tag tables),
//! its points with the sheet and device they are drawn at, and how it drifts from a
//! connection's tags or a PLC tag table.
//!
//! Opening a drawing, its points and their CSV are free. The comparison (and its CSV) is
//! [`vt_store::Feature::DrawingDrift`], a local Pro feature. Adding drawn points to a
//! connection is free; the protocol's own tier applies when it connects.

use std::path::{Path, PathBuf};

use gpui::{Context, PathPromptOptions, UniformListScrollHandle};
use vt_app_core::ConnectionId;
use vt_app_core::drawings::{self, DrawingResult, Drift, PlcTag};

use super::licence::Upsell;
use super::{AppModel, Overlay};

/// Which list the sheet shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Points,
    Compare,
}

/// What the drawing is compared with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A saved connection: its running session's points, else its saved tags.
    Connection(ConnectionId),
    /// A PLC tag table file (Siemens XML, XLSX or CSV export, or any list the reader takes).
    File(PathBuf),
}

pub struct Compare {
    pub source: Source,
    /// The connection's or file's name.
    pub name: String,
    pub tags: Vec<PlcTag>,
    /// Each tag's point id in the running session, for its live value.
    pub point_ids: Vec<Option<u32>>,
    pub drift: Drift,
    /// The tags came from the saved settings: the connection was not running.
    pub from_settings: bool,
}

pub struct DrawingSheet {
    pub files: Vec<PathBuf>,
    pub result: DrawingResult,
    pub tab: Tab,
    pub compare: Option<Compare>,
    /// The compare list shows only rows that differ.
    pub only_differences: bool,
    /// The warnings and errors are listed in full.
    pub show_issues: bool,
    pub scroll: UniformListScrollHandle,
}

impl DrawingSheet {
    pub fn new(files: Vec<PathBuf>, result: DrawingResult) -> Self {
        Self {
            files,
            result,
            tab: Tab::Points,
            compare: None,
            only_differences: false,
            show_issues: false,
            scroll: UniformListScrollHandle::new(),
        }
    }

    /// The file names, for the title.
    pub fn title(&self) -> String {
        let names: Vec<String> = self
            .files
            .iter()
            .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .collect();
        match names.as_slice() {
            [] => "Drawing I/O list".to_owned(),
            [one] => one.clone(),
            [first, rest @ ..] => format!("{first} and {} more", rest.len()),
        }
    }

    /// The compare rows shown, as indexes into the drift's rows.
    pub fn compare_rows(&self) -> Vec<usize> {
        let Some(compare) = &self.compare else {
            return Vec::new();
        };
        compare
            .drift
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| !self.only_differences || row.kind.differs())
            .map(|(i, _)| i)
            .collect()
    }
}

#[derive(Default)]
pub struct DrawingsModel {
    pub sheet: Option<DrawingSheet>,
}

/// Reads the files and the points they give (several DXF/DWG sheets are read together).
pub fn read_paths(paths: &[PathBuf]) -> Result<DrawingResult, String> {
    let mut loaded = Vec::new();
    for path in paths {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let bytes = std::fs::read(path)
            .map_err(|error| format!("Cannot read {}: {error}", path.display()))?;
        loaded.push((name, bytes));
    }
    let refs: Vec<(&str, &[u8])> = loaded
        .iter()
        .map(|(n, b)| (n.as_str(), b.as_slice()))
        .collect();
    Ok(drawings::reader::read_files(&refs))
}

fn documents_dir() -> PathBuf {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    home.as_ref()
        .map(|home| home.join("Documents"))
        .filter(|documents| documents.is_dir())
        .or(home)
        .unwrap_or_else(std::env::temp_dir)
}

impl AppModel {
    /// Ask for drawing exports (several at once for DWG/DXF sheets), then open them.
    pub fn choose_drawing_files(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Open drawing I/O list".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let _ = this.update(cx, |model, cx| model.open_drawing_files(paths, cx));
        })
        .detach();
    }

    /// Read drawing exports into the sheet. Returns whether any point was found.
    pub fn open_drawing_files(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) -> bool {
        if paths.is_empty() {
            return false;
        }
        match read_paths(&paths) {
            Ok(result) => {
                let found = !result.points.is_empty();
                if !found && let Some(error) = result.errors.first() {
                    self.show_toast(error.message.clone(), true, cx);
                    return false;
                }
                self.drawings.sheet = Some(DrawingSheet::new(paths, result));
                self.overlay = Overlay::Drawings;
                cx.notify();
                found
            }
            Err(error) => {
                self.show_toast(error, true, cx);
                false
            }
        }
    }

    /// Open the sheet again on the last drawing, or ask for one.
    pub fn open_drawings(&mut self, cx: &mut Context<Self>) {
        if self.drawings.sheet.is_some() {
            self.overlay = Overlay::Drawings;
            cx.notify();
        } else {
            self.overlay = Overlay::None;
            self.choose_drawing_files(cx);
        }
    }

    pub fn set_drawing_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if let Some(sheet) = self.drawings.sheet.as_mut() {
            sheet.tab = tab;
        }
        cx.notify();
    }

    pub fn toggle_drawing_differences(&mut self, cx: &mut Context<Self>) {
        if let Some(sheet) = self.drawings.sheet.as_mut() {
            sheet.only_differences = !sheet.only_differences;
        }
        cx.notify();
    }

    pub fn toggle_drawing_issues(&mut self, cx: &mut Context<Self>) {
        if let Some(sheet) = self.drawings.sheet.as_mut() {
            sheet.show_issues = !sheet.show_issues;
        }
        cx.notify();
    }

    /// Whether the comparison is locked in this licence (a Pro badge).
    pub fn drawing_drift_locked(&self) -> bool {
        !self
            .licensing
            .licence
            .allows(vt_store::Feature::DrawingDrift)
    }

    /// The connections a drawing can be compared with: any client whose tags are known.
    pub fn drawing_compare_targets(&self) -> Vec<(ConnectionId, String)> {
        self.workspace
            .connections
            .iter()
            .filter(|c| {
                let live = self.live.get(&c.id).is_some_and(|l| !l.points.is_empty());
                live || drawings::plc_tags_from_spec(&c.spec).is_some()
            })
            .map(|c| (c.id, c.name.clone()))
            .collect()
    }

    /// The tags a connection has now, with their live point ids.
    fn connection_tags(
        &self,
        connection: ConnectionId,
    ) -> Option<(Vec<PlcTag>, Vec<Option<u32>>, bool)> {
        if let Some(live) = self.live.get(&connection).filter(|l| !l.points.is_empty()) {
            let tags = drawings::plc_tags_from_points(&live.points);
            let ids = live.points.iter().map(|p| Some(p.id)).collect();
            return Some((tags, ids, false));
        }
        let saved = self.workspace.connection(connection)?;
        let tags = drawings::plc_tags_from_spec(&saved.spec)?;
        let ids = vec![None; tags.len()];
        Some((tags, ids, true))
    }

    /// Compare the drawing with a connection's tags (Pro).
    pub fn compare_drawing_with(&mut self, connection: ConnectionId, cx: &mut Context<Self>) {
        if self.drawings.sheet.is_none() || !self.pro_allows(Upsell::DrawingDrift, cx) {
            return;
        }
        let Some(name) = self
            .workspace
            .connection(connection)
            .map(|c| c.name.clone())
        else {
            return;
        };
        let Some((tags, point_ids, from_settings)) = self.connection_tags(connection) else {
            self.show_toast(
                format!("Connect {name} first: its tags are known once it lists its points."),
                true,
                cx,
            );
            return;
        };
        if let Some(sheet) = self.drawings.sheet.as_mut() {
            let drift = drawings::drift(&sheet.result.points, &tags);
            sheet.compare = Some(Compare {
                source: Source::Connection(connection),
                name,
                tags,
                point_ids,
                drift,
                from_settings,
            });
            sheet.tab = Tab::Compare;
        }
        cx.notify();
    }

    /// Compare the drawing with a PLC tag table file (Pro): ask for it first.
    pub fn choose_drawing_tag_table(&mut self, cx: &mut Context<Self>) {
        if self.drawings.sheet.is_none() || !self.pro_allows(Upsell::DrawingDrift, cx) {
            return;
        }
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Compare with PLC tag table".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |model, cx| model.compare_drawing_with_file(&path, cx));
        })
        .detach();
    }

    /// Compare the drawing with the tags of a PLC tag table file (Pro).
    pub fn compare_drawing_with_file(&mut self, path: &Path, cx: &mut Context<Self>) {
        if self.drawings.sheet.is_none() || !self.pro_allows(Upsell::DrawingDrift, cx) {
            return;
        }
        let read = match read_paths(&[path.to_path_buf()]) {
            Ok(read) => read,
            Err(error) => {
                self.show_toast(error, true, cx);
                return;
            }
        };
        if read.points.is_empty() {
            let message = read
                .errors
                .first()
                .map_or_else(|| "No tags in that file".to_owned(), |e| e.message.clone());
            self.show_toast(message, true, cx);
            return;
        }
        let tags: Vec<PlcTag> = read
            .points
            .iter()
            .map(|p| PlcTag {
                name: p.tag.clone(),
                address: p.address.clone(),
                data_type: match p.point_type {
                    drawings::PointType::Di | drawings::PointType::Do => "Bool".to_owned(),
                    drawings::PointType::Ai | drawings::PointType::Ao => "Int".to_owned(),
                    drawings::PointType::Comm => String::new(),
                },
                description: p.description.clone(),
            })
            .collect();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if let Some(sheet) = self.drawings.sheet.as_mut() {
            let drift = drawings::drift(&sheet.result.points, &tags);
            let point_ids = vec![None; tags.len()];
            sheet.compare = Some(Compare {
                source: Source::File(path.to_path_buf()),
                name,
                tags,
                point_ids,
                drift,
                from_settings: false,
            });
            sheet.tab = Tab::Compare;
        }
        cx.notify();
    }

    /// Read the comparison's side again (the connection's points may have changed).
    pub fn refresh_drawing_compare(&mut self, cx: &mut Context<Self>) {
        let Some(source) = self
            .drawings
            .sheet
            .as_ref()
            .and_then(|s| s.compare.as_ref())
            .map(|c| c.source.clone())
        else {
            return;
        };
        match source {
            Source::Connection(connection) => self.compare_drawing_with(connection, cx),
            Source::File(path) => self.compare_drawing_with_file(&path, cx),
        }
    }

    /// The drawn points the compared connection doesn't have yet, added to it.
    pub fn add_drawing_points_to_connection(&mut self, cx: &mut Context<Self>) {
        let Some(sheet) = self.drawings.sheet.as_ref() else {
            return;
        };
        let Some(compare) = sheet.compare.as_ref() else {
            return;
        };
        let Source::Connection(connection) = compare.source else {
            return;
        };
        let missing: Vec<_> = compare
            .drift
            .rows
            .iter()
            .filter(|row| row.kind == drawings::DriftKind::OnlyInDrawing)
            .filter_map(|row| {
                row.drawing
                    .and_then(|i| sheet.result.points.get(i))
                    .cloned()
            })
            .collect();
        let Some(saved) = self.workspace.connection(connection) else {
            return;
        };
        if saved.read_only() {
            self.show_toast(
                format!("{} is a team connection you can't edit.", saved.name),
                true,
                cx,
            );
            return;
        }
        let name = saved.name.clone();
        let mut spec = saved.spec.clone();
        let added = drawings::add_points(&mut spec, &missing);
        if added.added == 0 {
            let why = added
                .skipped
                .first()
                .map_or_else(String::new, |(tag, why)| format!(" {tag}: {why}"));
            self.show_toast(format!("Nothing to add to {name}.{why}"), true, cx);
            return;
        }
        self.workspace
            .update_connection(connection, name.clone(), spec);
        self.save(cx);
        if self.is_running(connection) {
            self.connect(connection, cx);
        }
        let mut message = format!(
            "Added {} {} to {name}.",
            added.added,
            if added.added == 1 { "point" } else { "points" }
        );
        if !added.skipped.is_empty() {
            message.push_str(&format!(
                " {} left out: their address isn't one this protocol reads.",
                added.skipped.len()
            ));
        }
        self.show_toast(message, !added.skipped.is_empty(), cx);
        self.refresh_drawing_compare(cx);
    }

    /// Whether the compared connection can take drawn points, and how many are missing.
    pub fn drawing_points_to_add(&self) -> Option<(String, usize)> {
        let sheet = self.drawings.sheet.as_ref()?;
        let compare = sheet.compare.as_ref()?;
        let Source::Connection(connection) = compare.source else {
            return None;
        };
        let saved = self.workspace.connection(connection)?;
        if !drawings::can_add(&saved.spec) || saved.read_only() {
            return None;
        }
        let missing = compare.drift.count(drawings::DriftKind::OnlyInDrawing);
        (missing > 0).then(|| (saved.name.clone(), missing))
    }

    /// Save the points (or, on the compare tab, the comparison) as CSV.
    pub fn export_drawing_csv(&mut self, cx: &mut Context<Self>) {
        let Some(sheet) = self.drawings.sheet.as_ref() else {
            return;
        };
        let stem = sheet
            .files
            .first()
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "drawing".to_owned());
        let compare_tab = sheet.tab == Tab::Compare && sheet.compare.is_some();
        if compare_tab && !self.pro_allows(Upsell::DrawingDrift, cx) {
            return;
        }
        let Some(sheet) = self.drawings.sheet.as_ref() else {
            return;
        };
        let (csv, suggested) = match sheet.compare.as_ref().filter(|_| compare_tab) {
            Some(compare) => (
                drawings::reader::drift::to_csv(
                    &compare.drift,
                    &sheet.result.points,
                    &compare.tags,
                ),
                format!("{stem} drift.csv"),
            ),
            None => (
                drawings::reader::to_csv(&sheet.result.points),
                format!("{stem} io-list.csv"),
            ),
        };
        let answer = cx.prompt_for_new_path(&documents_dir(), Some(suggested.as_str()));
        cx.spawn(async move |this, cx| {
            let picked = answer.await;
            let _ = this.update(cx, |model, cx| {
                if let Ok(Ok(Some(path))) = picked {
                    match std::fs::write(&path, csv) {
                        Ok(()) => model.show_toast(format!("Saved {}.", path.display()), false, cx),
                        Err(error) => model.show_toast(
                            format!("Cannot save {}: {error}", path.display()),
                            true,
                            cx,
                        ),
                    }
                }
            });
        })
        .detach();
    }

    /// The live value text of a compared tag, when its session is running.
    pub fn drawing_live_value(&self, compare: &Compare, tag: usize) -> Option<String> {
        let Source::Connection(connection) = compare.source else {
            return None;
        };
        let id = (*compare.point_ids.get(tag)?)?;
        let live = self.live.get(&connection)?;
        let index = live.points.iter().position(|p| p.id == id)?;
        let info = live.points.get(index)?;
        let reading = live.readings.get(usize::try_from(id).ok()?)?;
        if reading.quality == vt_protocol::Quality::Bad || !reading.value.is_finite() {
            return Some("—".to_owned());
        }
        Some(if info.boolean {
            if reading.value != 0.0 { "ON" } else { "OFF" }.to_owned()
        } else {
            vt_ui::chart::format_value(reading.value)
        })
    }
}

/// Whether a dropped file is a drawing export the sheet reads (not a document the assistant
/// takes): QElectroTech, AutomationML, STEP 7 SDF, AutoCAD drawings.
pub fn is_drawing_file(path: &Path) -> bool {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    matches!(ext.as_str(), "qet" | "aml" | "sdf" | "dwg" | "dxf")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_files_and_names_the_sheet() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("io.csv");
        std::fs::write(
            &path,
            "Symbolic address;PLC address;Function text\nSTART_PB;%I0.0;Start\n",
        )
        .expect("written");
        let result = read_paths(std::slice::from_ref(&path)).expect("read");
        assert_eq!(result.points.len(), 1);
        let sheet = DrawingSheet::new(vec![path.clone(), path], result);
        assert_eq!(sheet.title(), "io.csv and 1 more");
        assert!(is_drawing_file(Path::new("Lab.QET")));
        assert!(!is_drawing_file(Path::new("manual.pdf")));
    }
}
