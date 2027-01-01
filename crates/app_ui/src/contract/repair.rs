use core_document::{FeatureId, repair::Target};

#[derive(Debug, Clone, Copy)]
pub enum RepairAction {
    Open(FeatureId),
    Target(usize),
    Preview,
    Apply,
    Cancel,
}

#[derive(Debug)]
pub struct RepairView {
    pub name: String,
    pub targets: Vec<Target>,
    pub selected: Option<usize>,
    pub selection: String,
    pub busy: bool,
    pub ready: bool,
    pub report: String,
}
