//! Offline reading and example inspection. Recipe text is never executed.
use crate::contract::{Example, UiCommand};
use ui_kit::widgets::{primary_button, secondary_button};

struct Topic {
    kind: &'static str,
    title: String,
    body: &'static str,
    search: String,
    example: Option<Example>,
}
impl Topic {
    fn new(kind: &'static str, title: &str, body: &'static str, example: Option<Example>) -> Self {
        Self {
            kind,
            title: title.into(),
            body,
            search: format!("{kind} {title} {body}").to_lowercase(),
            example,
        }
    }
}
fn topics(
    guides: &[(&'static str, &'static str)],
    recipes: &[(&'static str, &'static str)],
) -> Vec<Topic> {
    let mut topics = vec![
        Topic::new(
            "Example",
            "Design workflow",
            "Inspect a sketch, a pad and a pocket. Select a feature in Model to read its parameters. Double-click to edit the example.",
            Some(Example::DesignWorkflow),
        ),
        Topic::new(
            "Example",
            "Sketcher basics",
            "Explore a fully dimensioned rectangle with a circular hole. Open the sketch in Model to inspect its constraints.",
            Some(Example::SketcherBasics),
        ),
    ];
    for &(stem, body) in recipes {
        let title = body
            .lines()
            .find_map(|l| l.strip_prefix("# "))
            .unwrap_or(stem);
        topics.push(Topic::new("Recipe", title, body, None));
    }
    for &(stem, text) in guides {
        let book = text
            .lines()
            .find_map(|l| l.strip_prefix("# "))
            .unwrap_or(stem);
        let mut title = book.to_string();
        let mut start = 0;
        let mut offset = 0;
        let mut code = false;
        for line in text.split_inclusive('\n') {
            if line.starts_with("```") {
                code = !code;
            }
            if !code && let Some(section) = line.strip_prefix("## ") {
                if !text[start..offset].trim().is_empty() {
                    topics.push(Topic::new("Guide", &title, &text[start..offset], None));
                }
                title = format!("{book} › {}", section.trim());
                start = offset;
            }
            offset += line.len();
        }
        if !text[start..].trim().is_empty() {
            topics.push(Topic::new("Guide", &title, &text[start..], None));
        }
    }
    topics
}

#[derive(Default)]
pub(super) struct Library {
    pub open: bool,
    query: String,
    topics: Vec<Topic>,
    hits: Vec<usize>,
    selected: usize,
}
impl Library {
    fn filter(&mut self) {
        let query = self.query.to_lowercase();
        let terms: Vec<_> = query.split_whitespace().collect();
        self.hits.clear();
        self.hits.extend(
            self.topics
                .iter()
                .enumerate()
                .filter(|(_, t)| terms.iter().all(|word| t.search.contains(word)))
                .map(|(i, _)| i),
        );
        if !terms.is_empty() {
            self.hits.sort_by_cached_key(|&i| {
                !self.topics[i].title.to_lowercase().contains(query.trim())
            });
        }
        if let Some(&i) = self.hits.first() {
            self.selected = i;
        }
    }
    pub(super) fn draw(
        &mut self,
        ctx: &egui::Context,
        inputs: &crate::contract::UiFrameInputs<'_>,
        commands: &mut Vec<UiCommand>,
        opening: bool,
    ) {
        if !self.open {
            return;
        }
        if self.topics.is_empty() {
            self.topics = topics(inputs.guides, inputs.recipes);
            self.filter();
        }
        let size = ctx.content_rect().size();
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::new("reference_library")).show(ctx, |ui| {
            ui.set_width((size.x - 64.).clamp(250., 1000.));
            ui.horizontal_wrapped(|ui| {
                ui.heading("Reference library");
                close = secondary_button(ui, "Close").clicked();
            });
            let search = ui.add(
                egui::TextEdit::singleline(&mut self.query)
                    .desired_width(f32::INFINITY)
                    .hint_text("Search guides, examples and recipes"),
            );
            super::widget_map::note(ui.ctx(), || "library-search".into(), search.rect);
            if opening {
                search.request_focus();
            }
            if search.changed() {
                self.filter();
            }
            ui.separator();
            let height = (size.y - 190.).clamp(130., 610.);
            if self.hits.is_empty() {
                ui.label("No matching references. Try fewer words.");
                return;
            }
            let narrow = ui.available_width() < 620.;
            let layout = if narrow {
                egui::Layout::top_down(egui::Align::Min)
            } else {
                egui::Layout::left_to_right(egui::Align::Min)
            };
            ui.with_layout(layout, |ui| {
                let list_h = if narrow { height * 0.35 } else { height };
                let list_w = if narrow {
                    ui.available_width()
                } else {
                    ui.available_width() * 0.36
                };
                ui.allocate_ui_with_layout(
                    egui::vec2(list_w, list_h),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt(("results", &self.query))
                            .max_height(list_h)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                for &i in &self.hits {
                                    let t = &self.topics[i];
                                    let row = ui.add(
                                        egui::Button::selectable(
                                            i == self.selected,
                                            format!("{} · {}", t.kind, t.title),
                                        )
                                        .wrap(),
                                    );
                                    if row.clicked() {
                                        self.selected = i;
                                    }
                                    if row.rect.intersects(ui.clip_rect()) {
                                        super::widget_map::note(
                                            ui.ctx(),
                                            || format!("library-result:{i}"),
                                            row.rect,
                                        );
                                    }
                                }
                            });
                    },
                );
                let topic = &self.topics[self.selected];
                let page_h = if narrow {
                    height - list_h - 10.
                } else {
                    height
                };
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), page_h),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt(("reader", self.selected))
                            .max_height(page_h)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.strong(&topic.title);
                                if let Some(example) = topic.example {
                                    let open = primary_button(ui, "Open example in new tab");
                                    super::widget_map::note(
                                        ui.ctx(),
                                        || "library-open".into(),
                                        open.rect,
                                    );
                                    if open.clicked() {
                                        commands.push(UiCommand::InspectExample(example));
                                        close = true;
                                    }
                                }
                                ui_kit::markdown::show(
                                    ui,
                                    ui.id().with(self.selected),
                                    topic.body,
                                    Default::default(),
                                );
                            });
                    },
                );
            });
        });
        if close || modal.should_close() {
            self.open = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn searches_inside_sections_without_splitting_recipe_code_or_running_it() {
        let mut lib = Library {
            topics: topics(
                &[(
                    "Shop",
                    "# Shop\n## Sizes\nFitting pins\n## Finish\nPolishing",
                )],
                &[("pin", "# Bore\n```lua\n## not a section\nmake_pin()\n```")],
            ),
            ..Default::default()
        };
        for (query, title) in [
            ("PINS shop", "Shop › Sizes"),
            ("make_pin", "Bore"),
            ("example pocket", "Design workflow"),
        ] {
            lib.query = query.into();
            lib.filter();
            assert_eq!(
                lib.hits
                    .iter()
                    .map(|&i| lib.topics[i].title.as_str())
                    .collect::<Vec<_>>(),
                [title]
            );
        }
        lib.query = "polishing pins".into();
        lib.filter();
        assert!(lib.hits.is_empty());
    }
}
