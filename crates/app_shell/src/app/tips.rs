//! Only consecutive, distinct pointer additions count. Bulk selection,
//! removal and a change of body start a new run.
use crate::{
    PrintCadApp,
    contract::{SelectionTip, SimilarSeed},
};
use uuid::Uuid;

#[derive(Default)]
pub(super) struct Picks {
    body: Option<Uuid>,
    edges: bool,
    count: usize,
    pub tip: Option<SelectionTip>,
}
impl Picks {
    fn added(&mut self, body: Uuid, edges: bool, count: usize) -> bool {
        if count == 1 {
            *self = Self {
                body: Some(body),
                edges,
                count,
                tip: None,
            };
            return false;
        }
        if self.body != Some(body) || self.edges != edges || count != self.count + 1 {
            *self = Self::default();
            return false;
        }
        self.count = count;
        count == 3
    }
    pub(super) fn visible(
        &self,
        body: Option<Uuid>,
        edges: usize,
        faces: usize,
        settings: &settings::UserSettings,
    ) -> Option<SelectionTip> {
        self.tip.filter(|tip| {
            settings.contextual_tips
                && !settings.dismissed_tips.contains(tip)
                && body == self.body
                && self.count == if self.edges { edges } else { faces }
        })
    }
}
impl PrintCadApp {
    pub(super) fn manual_pick(&mut self, body: Uuid, edges: bool, count: usize) {
        let tip = if edges {
            SelectionTip::TangentEdges
        } else {
            SelectionTip::SimilarFaces
        };
        let settings = &self.user_settings;
        let picks = &mut self.session.selection.manual_picks;
        if !settings.contextual_tips || settings.dismissed_tips.contains(&tip) {
            *picks = Default::default();
            return;
        }
        if !picks.added(body, edges, count) {
            return;
        }
        let relevant = if edges {
            let selected = &self.session.selection.edges;
            let Some(first) = selected.first() else {
                return;
            };
            let chain = super::edges::tangent_chain(&self.session.document, body, first.edge);
            selected
                .iter()
                .all(|h| h.body == body && chain.contains(&h.edge))
        } else {
            self.session
                .selection
                .face_highlight
                .as_ref()
                .and_then(|h| h.face)
                .is_some_and(|face| {
                    super::similar::available(
                        &self.session,
                        core_document::BodyId(body),
                        SimilarSeed::Face(face),
                    )
                })
        };
        if relevant {
            self.session.selection.manual_picks.tip = Some(tip);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeated_picks_exclude_bulk_changes_and_respect_saved_dismissals() {
        let mut run = Picks::default();
        let [a, b] = [1, 2].map(Uuid::from_u128);
        for (body, edges, n) in [
            (a, true, 1),
            (a, true, 3),
            (a, true, 1),
            (a, true, 2),
            (b, true, 3),
            (a, false, 1),
            (a, false, 2),
        ] {
            assert!(!run.added(body, edges, n));
        }
        assert!(run.added(a, false, 3));
        run.tip = Some(SelectionTip::SimilarFaces);
        let mut settings = settings::UserSettings::default();
        assert_eq!(run.visible(Some(a), 0, 3, &settings), run.tip);
        assert!(run.visible(Some(a), 0, 2, &settings).is_none());
        settings.dismissed_tips.push(SelectionTip::SimilarFaces);
        let json = serde_json::to_string(&settings).unwrap();
        let mut saved: settings::UserSettings = serde_json::from_str(&json).unwrap();
        assert!(run.visible(Some(a), 0, 3, &saved).is_none());
        saved.dismissed_tips.clear();
        saved.contextual_tips = false;
        assert!(run.visible(Some(a), 0, 3, &saved).is_none());
    }
}
