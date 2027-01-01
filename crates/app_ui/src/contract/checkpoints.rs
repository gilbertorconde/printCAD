use uuid::Uuid;

#[derive(Debug, Clone)]
pub enum CheckpointAction {
    Show,
    Save(String),
    Compare,
    Open(Uuid),
    OpenSaved,
    Remove(Uuid),
    Protect,
    Proceed,
    Close,
}

#[derive(Default)]
pub struct Checkpoints {
    pub open: bool,
    pub busy: bool,
    pub points: Vec<file_session::checkpoint::Point>,
    pub changes: Option<Vec<String>>,
    pub message: Option<String>,
    pub error: Option<String>,
    pub warning: Option<String>,
}
