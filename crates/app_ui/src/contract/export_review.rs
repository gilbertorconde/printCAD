//! Display data for a prepared, immutable export.
#[derive(Default)]
pub struct ExportReview {
    pub id: uuid::Uuid,
    pub slicer: bool,
    pub error: Option<String>,
    pub summary: String,
    pub files: Vec<OutputFile>,
    pub warnings: Vec<String>,
}

pub struct OutputFile {
    pub path: String,
    pub details: String,
    pub bodies: Vec<String>,
    pub image: Option<Vec<u8>>,
}
