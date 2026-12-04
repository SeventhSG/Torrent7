//! How the window was left: size, place, details height, columns and sorting. The file is
//! the ui.json 0.2.0 wrote.

use std::fs;

use serde::{Deserialize, Serialize};
use t7_core::{paths::DataDir, write_atomic};

pub const COLUMNS: [(&str, f32, bool); 10] = [
    ("Name", 0.0, false),
    ("Size", 76.0, true),
    ("Progress", 120.0, false),
    ("Status", 116.0, false),
    ("Down", 96.0, true),
    ("Up", 96.0, true),
    ("Time left", 96.0, true),
    ("Peers", 68.0, true),
    ("Ratio", 52.0, true),
    ("Added", 124.0, false),
];

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct ColumnState {
    pub header: String,
    pub width: f32,
    pub display_index: usize,
    pub visible: bool,
}

impl Default for ColumnState {
    fn default() -> Self {
        Self { header: String::new(), width: 80.0, display_index: 0, visible: true }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct UiState {
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub width: f64,
    pub height: f64,
    pub maximized: bool,
    pub details_height: f64,
    pub columns: Vec<ColumnState>,
    pub sort_column: Option<String>,
    pub sort_descending: bool,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            x: None,
            y: None,
            width: 1240.0,
            height: 780.0,
            maximized: false,
            details_height: 290.0,
            columns: Vec::new(),
            sort_column: None,
            sort_descending: false,
        }
    }
}

impl UiState {
    pub fn load(dir: &DataDir) -> Self {
        let mut state: Self = fs::read_to_string(dir.root.join("ui.json"))
            .ok()
            .and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok())
            .unwrap_or_default();
        state.tidy();
        state
    }

    pub fn save(&self, dir: &DataDir) {
        let written = fs::create_dir_all(&dir.root)
            .and_then(|()| write_atomic(&dir.root.join("ui.json"), &serde_json::to_string_pretty(self)?));
        if let Err(e) = written {
            t7_core::log::warn(&format!("ui.json: {e}"));
        }
    }

    /// Every known column exactly once, in display order, with a usable width.
    pub fn tidy(&mut self) {
        let saved = std::mem::take(&mut self.columns);
        self.columns = COLUMNS
            .iter()
            .enumerate()
            .map(|(i, (header, width, _))| {
                saved.iter().find(|c| c.header == *header).cloned().unwrap_or(ColumnState {
                    header: (*header).into(),
                    width: *width,
                    display_index: i,
                    // Newest first already says when; the column is there for those who want it.
                    visible: *header != "Added",
                })
            })
            .collect();
        self.columns.sort_by_key(|c| c.display_index);
        for (i, column) in self.columns.iter_mut().enumerate() {
            column.display_index = i;
            column.width = if column.width.is_finite() { column.width.clamp(48.0, 600.0) } else { 80.0 };
            column.visible |= column.header == "Name";
        }
        self.width = self.width.clamp(980.0, 8000.0);
        self.height = self.height.clamp(600.0, 8000.0);
        self.details_height = self.details_height.clamp(160.0, 2000.0);
    }

    pub fn move_column(&mut self, header: &str, by: i32) {
        let Some(from) = self.columns.iter().position(|c| c.header == header) else { return };
        // Step over hidden columns, which the user cannot see moving.
        let mut to = from as i32 + by;
        while to >= 0 && (to as usize) < self.columns.len() && !self.columns[to as usize].visible {
            to += by;
        }
        if to < 0 || to as usize >= self.columns.len() {
            return;
        }
        self.columns.swap(from, to as usize);
        for (i, column) in self.columns.iter_mut().enumerate() {
            column.display_index = i;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_0_2_0_wrote_and_fills_the_gaps() {
        let mut state: UiState = serde_json::from_str(
            r#"{"Width":1300,"Height":800,"DetailsHeight":300,"SortColumn":"Added","SortDescending":true,
                "Columns":[{"Header":"Size","Width":99,"DisplayIndex":0,"Visible":false},
                           {"Header":"Gone","Width":5,"DisplayIndex":1,"Visible":true}]}"#,
        )
        .unwrap();
        state.tidy();
        assert_eq!(state.columns.len(), COLUMNS.len());
        let size = state.columns.iter().find(|c| c.header == "Size").unwrap();
        assert_eq!((size.width, size.visible), (99.0, false));
        assert!(state.columns.iter().all(|c| c.header != "Gone"));
    }

    #[test]
    fn moving_skips_hidden_columns() {
        let mut state = UiState::default();
        state.tidy();
        state.columns[1].visible = false;
        state.move_column("Progress", -1);
        assert_eq!(state.columns[0].header, "Progress");
        state.move_column("Progress", -1);
        assert_eq!(state.columns[0].header, "Progress");
    }
}
