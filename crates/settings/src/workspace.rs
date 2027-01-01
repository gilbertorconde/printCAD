//! Layout-only snapshots shared by session restore and named workspaces.
use super::{ToolbarLayout, UserSettings};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PropertyTab {
    View,
    #[default]
    Data,
    Graph,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PanelLayout {
    /// Each resizable panel's width or height in points, by panel name.
    pub sizes: BTreeMap<String, f32>,
    pub console_open: bool,
    pub assistant_open: bool,
    pub property_page: PropertyTab,
    pub tree_share: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Workspace {
    pub panels: PanelLayout,
    pub folded: bool,
    pub log: bool,
    pub toolbars: ToolbarLayout,
    pub tabs: bool,
    pub order: Vec<String>,
    pub ribbon: bool,
    pub pins: BTreeMap<String, Vec<String>>,
    pub hide_tools: bool,
}

impl Workspace {
    pub fn capture(panels: PanelLayout, s: &UserSettings) -> Self {
        Self {
            panels,
            folded: s.left_panel_folded,
            log: s.rendering.show_log_panel,
            toolbars: s.toolbars.clone(),
            tabs: s.workbench_tabs,
            order: s.workbench_order.clone(),
            ribbon: s.tabbed_tool_ribbon,
            pins: s.tool_panel_pins.clone(),
            hide_tools: s.hide_toolbars,
        }
    }

    /// Restore presentation only. A workspace never selects a workbench.
    pub fn apply(&self, s: &mut UserSettings) {
        s.left_panel_folded = self.folded;
        s.rendering.show_log_panel = self.log;
        s.toolbars.clone_from(&self.toolbars);
        s.workbench_tabs = self.tabs;
        s.workbench_order.clone_from(&self.order);
        s.tabbed_tool_ribbon = self.ribbon;
        s.tool_panel_pins.clone_from(&self.pins);
        s.hide_toolbars = self.hide_tools;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn workspace_restores_hidden_panels_and_groups_without_rolling_back_other_settings() {
        let mut s = UserSettings {
            left_panel_folded: true,
            tabbed_tool_ribbon: true,
            ..Default::default()
        };
        s.rendering.show_log_panel = true;
        s.tool_panel_pins
            .insert("kit".into(), vec!["sketch".into()]);
        s.toolbars.rows = vec![vec!["kit/Create".into(), "kit/Edit".into()]];
        let panels = PanelLayout {
            sizes: BTreeMap::from([("assistant_panel".into(), 460.)]),
            property_page: PropertyTab::Graph,
            tree_share: Some(0.65),
            console_open: true,
            ..Default::default()
        };
        s.workspaces
            .insert("Wide".into(), Workspace::capture(panels.clone(), &s));
        let saved: UserSettings = serde_json::from_slice(&serde_json::to_vec(&s).unwrap()).unwrap();
        let mut current = UserSettings {
            fps_cap: 75.,
            hide_toolbars: true,
            ..Default::default()
        };
        let wide = &saved.workspaces["Wide"];
        wide.apply(&mut current);
        assert_eq!(wide.panels, panels);
        assert!(
            current.left_panel_folded
                && current.rendering.show_log_panel
                && current.tabbed_tool_ribbon
                && !current.hide_toolbars
        );
        assert_eq!(current.toolbars.rows, s.toolbars.rows);
        assert_eq!(current.tool_panel_pins, s.tool_panel_pins);
        assert_eq!(current.fps_cap, 75.);
    }
}
