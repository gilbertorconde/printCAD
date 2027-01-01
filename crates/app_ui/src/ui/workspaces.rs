//! Named window layouts. No document, task or workbench state crosses this boundary.
use super::{PanelLayout, PropertyTab, SettingsEdit, UiCommand, UiLayer};
use settings::{UserSettings, Workspace};
use ui_kit::tokens::*;
use ui_kit::widgets::{primary_button, secondary_button};

pub(super) struct Preset {
    pub name: &'static str,
    left: f32,
    right: f32,
    share: f32,
    page: PropertyTab,
    ribbon: bool,
    focus: bool,
}

pub(super) const PRESETS: [Preset; 6] = [
    Preset {
        name: "Modeling",
        left: 300.,
        right: 300.,
        share: super::combo_view::TREE_SHARE,
        page: PropertyTab::Data,
        ribbon: false,
        focus: false,
    },
    Preset {
        name: "Sketching",
        left: 250.,
        right: 380.,
        share: 0.65,
        page: PropertyTab::Data,
        ribbon: true,
        focus: false,
    },
    Preset {
        name: "Assembly",
        left: 400.,
        right: 340.,
        share: 0.72,
        page: PropertyTab::Graph,
        ribbon: false,
        focus: false,
    },
    Preset {
        name: "Inspection",
        left: 350.,
        right: 360.,
        share: 0.35,
        page: PropertyTab::View,
        ribbon: false,
        focus: false,
    },
    Preset {
        name: "Printing",
        left: 280.,
        right: 400.,
        share: 0.42,
        page: PropertyTab::Data,
        ribbon: true,
        focus: false,
    },
    Preset {
        name: "Focus",
        left: 300.,
        right: 280.,
        share: 0.55,
        page: PropertyTab::Data,
        ribbon: false,
        focus: true,
    },
];

impl Preset {
    fn layout(&self) -> Workspace {
        let sizes = [
            ("combo_view", self.left),
            ("task_panel", self.right),
            ("assistant_panel", 380.),
            ("console_panel", 200.),
            ("log_panel", 160.),
        ]
        .into_iter()
        .map(|(key, v)| (key.into(), v))
        .collect();
        Workspace {
            panels: PanelLayout {
                sizes,
                property_page: self.page,
                tree_share: Some(self.share),
                ..Default::default()
            },
            folded: self.focus,
            hide_tools: self.focus,
            tabs: true,
            log: false,
            toolbars: Default::default(),
            order: Vec::new(),
            pins: Default::default(),
            ribbon: self.ribbon,
        }
    }
}

pub(super) enum Request {
    Load(String),
    Previous,
    Save,
    Forget(String),
}
pub(super) enum Save {
    Name(String),
    Forget(String),
}

fn preset(name: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| p.name.eq_ignore_ascii_case(name))
}

fn switch(layout: Workspace, previous: Workspace) -> SettingsEdit {
    SettingsEdit::new(move |s| {
        layout.apply(s);
        s.previous_workspace = Some(previous.clone());
    })
}

impl UiLayer {
    fn capture_workspace(&self, settings: &UserSettings) -> Workspace {
        let mut panels = self.panel_layout();
        // A panel that has not opened yet must not inherit another layout's size.
        for (name, size) in PRESETS[0].layout().panels.sizes {
            panels.sizes.entry(name).or_insert(size);
        }
        Workspace::capture(panels, settings)
    }
    pub(super) fn workspace_request(
        &mut self,
        request: Request,
        s: &UserSettings,
        commands: &mut Vec<UiCommand>,
    ) {
        let next = match request {
            Request::Save => {
                self.workspace_save = Some(Save::Name(String::new()));
                return;
            }
            Request::Forget(name) => {
                self.workspace_save = Some(Save::Forget(name));
                return;
            }
            Request::Previous => s.previous_workspace.clone(),
            Request::Load(name) => s
                .workspaces
                .get(&name)
                .cloned()
                .or_else(|| preset(&name).map(Preset::layout)),
        };
        let Some(next) = next else {
            return;
        };
        let previous = self.capture_workspace(s);
        if previous == next {
            return;
        }
        self.restore_panel_layout(&next.panels);
        commands.push(UiCommand::EditSettings(switch(next, previous)));
        self.ctx.request_repaint();
    }

    pub(super) fn save_workspace(&mut self, s: &UserSettings, commands: &mut Vec<UiCommand>) {
        let Some(dialog) = &mut self.workspace_save else {
            return;
        };
        let mut commit = false;
        let mut cancel = false;
        let modal=egui::Modal::new(egui::Id::new("workspace_layout"))
            .frame(egui::Frame::new().fill(BG1).stroke(egui::Stroke::new(1.,BORDER_STRONG)).corner_radius(RADIUS_LG as u8).shadow(SHADOW_DIALOG).inner_margin(egui::Margin::symmetric(18,16)))
            .backdrop_color(egui::Color32::from_black_alpha(140))
            .show(&self.ctx,|ui|{
                ui.set_width(360.);
                ui.spacing_mut().item_spacing.y=SPACE_2;
                let (label,valid)=match dialog {
                    Save::Name(name)=>{
                        ui.heading("Save workspace");
                        let field=ui.add(egui::TextEdit::singleline(name).hint_text("Layout name").desired_width(f32::INFINITY).char_limit(48));
                        field.request_focus();
                        let name=name.trim();
                        let replace=preset(name).is_some() || s.workspaces.contains_key(name);
                        let valid=!name.is_empty() && !name.eq_ignore_ascii_case("Previous layout");
                        if replace{ui.label("Replace this layout with the current arrangement?");}
                        else if !name.is_empty() && !valid{ui.label("Choose a different name.");}
                        if valid && !replace && ui.input(|i|i.key_pressed(egui::Key::Enter)){commit=true;}
                        (if replace{"Replace"}else{"Save"},valid)
                    }
                    Save::Forget(name)=>{
                        let label=if preset(name).is_some(){"Reset"}else{"Delete"};
                        ui.heading(format!("{label} {name}?"));
                        ui.label("This removes the saved arrangement only. The current layout stays open.");
                        (label,true)
                    }
                };
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui|{
                    ui.add_enabled_ui(valid,|ui|{if primary_button(ui,label).clicked(){commit=true;}});
                    cancel=secondary_button(ui,"Cancel").clicked();
                });
            });
        if cancel || modal.should_close() {
            self.workspace_save = None;
            return;
        }
        if !commit {
            return;
        }
        let edit = match self.workspace_save.take().unwrap() {
            Save::Name(name) => {
                let name = name.trim();
                let name = preset(name).map_or(name, |p| p.name).to_owned();
                let saved = self.capture_workspace(s);
                SettingsEdit::new(move |s| {
                    s.workspaces.insert(name.clone(), saved.clone());
                })
                .noting("Workspace saved")
            }
            Save::Forget(name) => SettingsEdit::new(move |s| {
                s.workspaces.remove(&name);
            })
            .noting("Saved layout removed"),
        };
        commands.push(UiCommand::EditSettings(edit));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn switching_to_focus_keeps_the_unsaved_arrangement_for_the_return_trip() {
        let mut s = UserSettings::default();
        s.toolbars.rows = vec![vec!["kit/Edit".into()]];
        let mut original = PRESETS[0].layout().panels;
        original.sizes.insert("task_panel".into(), 412.);
        original.console_open = true;
        let before = Workspace::capture(original, &s);
        let focus = preset("Focus").unwrap().layout();
        switch(focus.clone(), before.clone()).apply(&mut s);
        assert!(s.hide_toolbars && s.left_panel_folded);
        let back = s.previous_workspace.clone().unwrap();
        switch(back.clone(), focus.clone()).apply(&mut s);
        assert_eq!(Workspace::capture(back.panels, &s), before);
        assert_eq!(s.previous_workspace, Some(focus));
    }
}
