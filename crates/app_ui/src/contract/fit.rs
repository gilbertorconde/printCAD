use settings::FitKind;
#[derive(Clone, Copy, Debug)]
pub enum FitAction {
    Open,
    Close,
    UseFirst,
    UseSecond,
    Kind(FitKind),
    Preview,
    Hide,
    Reset,
}
#[derive(Default)]
pub struct FitView {
    pub kind: FitKind,
    pub first: Option<String>,
    pub second: Option<String>,
    pub reading: Option<(&'static str, f64)>,
    pub message: Option<String>,
    pub preview: bool,
}
