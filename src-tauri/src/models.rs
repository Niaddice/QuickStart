use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DockEdge {
    Left,
    Right,
    Top,
    Bottom,
}

impl Default for DockEdge {
    fn default() -> Self {
        Self::Right
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PanelStyle {
    /// Style 1: 毛玻璃胶囊 (default)
    Glass,
    /// Style 2: 悬浮灵动岛
    Pill,
}

impl Default for PanelStyle {
    fn default() -> Self {
        Self::Glass
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    #[serde(default)]
    pub style: PanelStyle,
    #[serde(default)]
    pub edge: DockEdge,
    #[serde(default = "default_rows")]
    pub rows: u32,
    #[serde(default = "default_cols")]
    pub cols: u32,
    #[serde(default = "default_true")]
    pub auto_hide: bool,
    #[serde(default = "default_true")]
    pub hide_in_fullscreen: bool,
    #[serde(default = "default_hover_delay")]
    pub hover_delay_ms: u64,
    #[serde(default = "default_true")]
    pub show_indicator: bool,
    /// 0.0..=1.0 position along the docked edge (0.5 = centered)
    #[serde(default = "default_offset_ratio")]
    pub edge_offset_ratio: f64,
}

fn default_rows() -> u32 {
    1
}
fn default_cols() -> u32 {
    6
}
fn default_true() -> bool {
    true
}
fn default_hover_delay() -> u64 {
    120
}
fn default_offset_ratio() -> f64 {
    0.5
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            style: PanelStyle::Glass,
            edge: DockEdge::Right,
            rows: default_rows(),
            cols: default_cols(),
            auto_hide: true,
            hide_in_fullscreen: true,
            hover_delay_ms: default_hover_delay(),
            show_indicator: true,
            edge_offset_ratio: default_offset_ratio(),
        }
    }
}

impl AppSettings {
    pub fn clamp(&mut self) {
        if self.edge == DockEdge::Bottom {
            self.edge = DockEdge::Right;
        }
        self.rows = self.rows.clamp(1, 6);
        self.cols = self.cols.clamp(1, 12);
        self.hover_delay_ms = self.hover_delay_ms.clamp(0, 600);
        self.edge_offset_ratio = self.edge_offset_ratio.clamp(0.02, 0.98);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutItem {
    pub id: String,
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub args: Option<String>,
    #[serde(default)]
    pub icon_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_data: Option<String>,
    /// "app" | "folder" | "file" | "shortcut"
    pub kind: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppData {
    #[serde(default)]
    pub settings: AppSettings,
    #[serde(default)]
    pub items: Vec<ShortcutItem>,
}
