//! Match one worker snapshot to the tab that submitted it. A body UUID
//! alone need not distinguish two tabs with the same model open.
use super::session_state::Builds;
use crate::{PrintCadApp, contract::OperationStatus};
use core_document::{BodyId, Document};
use kernel_worker::Operation;

impl PrintCadApp {
    pub(super) fn operation_status(&self) -> Option<OperationStatus> {
        let mut operation = self.kernel_worker.activity()?;
        let owner = operation.body.as_mut().and_then(|body| {
            let session = self.session_at(self.tab_index_of_body(body)?)?;
            if let Some(serial) = operation.serial
                && session.builds.serials.get(body) != Some(&serial)
            {
                return None;
            }
            Some(session)
        });
        let queued = self.sessions().map(|s| s.builds.out.waiting_count()).sum();
        Some(describe(
            operation,
            owner.map(|s| (&s.document, &s.builds, s.tab != self.session.tab)),
            queued,
        ))
    }
}

fn describe(
    op: Operation,
    owner: Option<(&Document, &Builds, bool)>,
    queued_edits: usize,
) -> OperationStatus {
    let mut title = String::new();
    let mut geometry = None;
    if let (Some((doc, builds, parked)), Some(body)) = (owner, op.body.map(BodyId)) {
        if parked {
            title.push_str(doc.name());
            title.push_str(" · ");
        }
        if let Some(part) = doc.body(body) {
            title.push_str(&part.name);
        }
        if let Some(feature) = op.feature.and_then(|id| doc.get_feature_meta(id)) {
            title.push_str(" › ");
            title.push_str(&feature.name);
        }
        if op.serial.is_some() {
            let preview = builds.out.preview(body.0).is_some();
            let showing = builds.previews.contains_key(&body);
            let built = doc.derived().imported_geometry(body).is_some();
            geometry = Some(match (showing, built, preview) {
                (true, _, true) => "Showing previous preview · rebuilding preview",
                (true, _, false) => "Showing previous preview · rebuilding model",
                (_, true, true) => "Last valid shape · rebuilding preview",
                (_, true, false) => "Last valid shape · rebuilding model",
                (_, false, true) => "Building first preview",
                (_, false, false) => "Building first shape",
            });
        }
    }
    let mut stage = op.status;
    if title.is_empty() {
        title = stage.take().unwrap_or_else(|| "Working…".into());
    }
    OperationStatus {
        title,
        stage,
        elapsed: op.elapsed,
        progress: op.progress,
        queued_edits,
        geometry,
        token: op.cancellable.then_some(op.token),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_parked_build_names_its_own_body_and_distinguishes_the_last_shape_from_a_preview() {
        let mut doc = Document::new("Other tab");
        let body = doc.create_body(Some("Carriage".into()));
        let mut builds = Builds::default();
        let status = |doc: &Document, builds: &Builds| {
            describe(
                Operation {
                    token: 9,
                    serial: Some(5),
                    body: Some(body.0),
                    feature: None,
                    elapsed: std::time::Duration::from_secs(3),
                    status: Some("Meshing".into()),
                    progress: Some((2, 9)),
                    cancellable: true,
                },
                Some((doc, builds, true)),
                1,
            )
        };
        builds.out.sent(body.0, None);
        let first = status(&doc, &builds);
        assert!(first.title.contains("Other tab") && first.title.contains("Carriage"));
        assert_eq!(first.geometry, Some("Building first shape"));
        doc.derived_mut().set_imported_geometry(
            body,
            crate::test_support::geometry(crate::test_support::block([1.; 3], [0.; 3])),
        );
        builds.out.sent(body.0, Some(uuid::Uuid::from_u128(1)));
        let preview = status(&doc, &builds);
        assert_eq!(
            preview.geometry,
            Some("Last valid shape · rebuilding preview")
        );
        assert_eq!(preview.token, Some(9));
    }
}
