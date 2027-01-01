use core_document::BodyId;
use doc_render::print_layout::orientations::Candidate;

#[derive(Clone, Copy, Debug)]
pub enum OrientationAction {
    Compare,
    Custom([f64; 3]),
    Load([f64; 3]),
    EditDown([f64; 3]),
    Apply(usize),
    Close,
}

#[derive(Default)]
pub struct OrientationView {
    pub part: Option<BodyId>,
    pub name: String,
    pub load: [f64; 3],
    pub custom: [f64; 3],
    pub rows: Vec<Candidate>,
    pub pending: bool,
    pub message: Option<String>,
}
