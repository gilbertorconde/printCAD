use core_document::expr::Quantity;
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MeasureMode {
    #[default]
    Auto,
    Distance,
    Angle,
    Diameter,
    Thickness,
    Clearance,
    Path,
    Area,
    Bounds,
}
#[derive(Debug, Clone, PartialEq)]
pub enum MeasureAction {
    Mode(MeasureMode),
    Precision(usize),
    Heatmap(bool),
    Threshold(f32),
    Pin,
    TogglePins,
    Repair(u64),
    Reconnect,
    CancelRepair,
    UndoRepair(u64),
    Restore(u64),
    Delete(u64),
    TogglePin(u64),
    Highlight(Option<u64>),
    Offset(u64, [f32; 2]),
    Parameter(usize),
    Reference(usize),
    Send(usize),
    CycleSnap,
}
#[derive(Debug, Clone, PartialEq)]
pub struct MeasureRow {
    pub label: String,
    pub quantity: Quantity,
    pub referenceable: bool,
}
#[derive(Debug, Clone, PartialEq)]
pub struct MeasureEntry {
    pub id: u64,
    pub title: String,
    pub value: Option<Quantity>,
    pub pinned: bool,
    pub stale: bool,
    pub repaired: bool,
}
#[derive(Debug, Clone, PartialEq)]
pub struct MeasureDimension {
    pub id: u64,             // 0 = current; others history id
    pub ends: [[f32; 2]; 2], // relative to viewport top left, in egui points. For leader, both ends coincide
    pub offset: [f32; 2],    // displacement in points relative to midpoint
    pub label: String,
    pub preview: bool,
    pub highlighted: bool,
}
#[derive(Debug, Clone, PartialEq)]
pub struct MeasureBar {
    pub unit: Option<core_document::Unit>,
    pub repairing: Option<bool>,
    pub document_unit: core_document::Unit,
    pub labels: Vec<String>,
    pub pair: Option<[(usize, String); 2]>,
    pub mode: MeasureMode,
    pub precision: usize,
    pub heatmap: bool,
    pub threshold_mm: f32,
    pub rows: Vec<MeasureRow>, // first is primary
    pub notice: String,
    pub preview: bool,
    pub snap: String,
    pub history: Vec<MeasureEntry>,
    pub pins_visible: bool,
    pub can_send: bool,
}
