//! Read-only print evidence for the visible bodies of one tab.
#[derive(Debug, Clone, Copy)]
pub enum PrintAction {
    Run,
    Close,
    Zoom(usize, usize),
}

#[derive(Debug)]
pub struct PrintFinding {
    pub description: String,
    pub bounds: [[f32; 3]; 2],
}

#[derive(Debug)]
pub struct PrintCheck {
    pub label: String,
    pub threshold: String,
    pub measured: usize,
    pub sampled: bool,
    pub missing: Vec<String>,
    pub findings: Vec<PrintFinding>,
}

#[derive(Debug)]
pub enum PrintReport {
    Pending,
    Stale,
    Unavailable(String),
    Ready(Vec<PrintCheck>),
}
