//! A body-scoped selection preview. The host keeps the geometry and edits only
//! the proposed set until Done.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SimilarKind {
    Radius,
    Holes,
    Parallel,
    Length,
    Tangent,
}

impl SimilarKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Radius => "Equal radii",
            Self::Holes => "Matching holes",
            Self::Parallel => "Parallel faces",
            Self::Length => "Equal-length edges",
            Self::Tangent => "Tangent surfaces",
        }
    }
    pub fn angular(self) -> bool {
        matches!(self, Self::Parallel | Self::Tangent)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SimilarSeed {
    Face(u32),
    Edge(u32),
}

pub struct SimilarRow {
    pub id: u32,
    pub included: bool,
}

pub struct SimilarView {
    pub body: String,
    pub edge: bool,
    pub kinds: Vec<SimilarKind>,
    pub kind: SimilarKind,
    pub tolerance: f64,
    pub rows: Vec<SimilarRow>,
    pub error: Option<String>,
    pub busy: bool,
    pub hovered: Option<u32>,
}

#[derive(Debug, Clone, Copy)]
pub enum SimilarAction {
    Start,
    Kind(SimilarKind),
    Tolerance(f64),
    Include(u32, bool),
    All(bool),
    Hover(Option<u32>),
    Apply,
    Cancel,
}
