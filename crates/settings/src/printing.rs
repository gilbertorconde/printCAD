//! Printer and material combinations. The active profile lives in the printing
//! settings; switching exchanges it with one of the parked profiles.
use super::{PrintCompensation, PrintingSettings};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PrintProfile {
    pub name: String,
    pub bed_mm: [f32; 3],
    pub origin_center: bool,
    pub nozzle_mm: f64,
    pub layer_mm: f64,
    pub extrusion_mm: f64,
    pub min_wall_mm: f64,
    pub min_detail_mm: f64,
    /// Per-side radial allowance for a press, sliding or loose fit, in mm.
    pub fit_mm: [f64; 3],
    pub compensation: Option<PrintCompensation>,
    pub apply_compensation: bool,
}

impl Default for PrintProfile {
    fn default() -> Self {
        Self {
            name: "Default".into(),
            bed_mm: [220., 220., 250.],
            origin_center: false,
            nozzle_mm: 0.4,
            layer_mm: 0.2,
            extrusion_mm: 0.45,
            min_wall_mm: 0.8,
            min_detail_mm: 0.4,
            fit_mm: [0., 0.15, 0.3],
            compensation: None,
            apply_compensation: false,
        }
    }
}

impl Default for PrintCompensation {
    fn default() -> Self {
        Self {
            scale: [1.; 3],
            holes: 0.,
            bosses: 0.,
            from: String::new(),
        }
    }
}

impl PrintingSettings {
    pub fn switch_profile(&mut self, index: usize) {
        std::mem::swap(&mut self.active, &mut self.others[index]);
    }

    pub fn name_available(&self, name: &str) -> bool {
        let name = name.trim();
        !name.is_empty()
            && !std::iter::once(&self.active)
                .chain(&self.others)
                .any(|p| p.name.eq_ignore_ascii_case(name))
    }

    /// Keep the current values under a new name, optionally retaining the original.
    pub fn name_profile(&mut self, name: &str, copy: bool) -> bool {
        if !self.name_available(name) {
            return false;
        }
        if copy {
            self.others.push(self.active.clone());
        }
        self.active.name = name.trim().into();
        true
    }

    pub fn reset_page(&mut self) {
        let name = std::mem::take(&mut self.active.name);
        let others = std::mem::take(&mut self.others);
        *self = Self {
            active: PrintProfile {
                name,
                ..Default::default()
            },
            others,
            ..Default::default()
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_printer_and_calibration_survive_switches_and_restart() {
        let mut settings: PrintingSettings=serde_json::from_str(r#"{"bed_mm":[155,190,210],"origin_center":true,"compensation":{"scale":[1.02,1.01,1.0],"holes":0.07},"apply_compensation":true,"slicer_command":"slice {file}"}"#).unwrap();
        assert!(settings.name_profile("PETG", false));
        assert!(settings.name_profile("  Resin ", true));
        settings.active.bed_mm = [90., 80., 100.];
        settings.active.compensation = None;
        settings.active.apply_compensation = false;
        settings.active.min_wall_mm = 0.5;
        settings.active.fit_mm = [-0.03, 0.1, 0.2];
        assert!(!settings.name_profile(" petg ", true));
        assert!(!settings.name_profile("  ", false));
        let bytes = serde_json::to_vec(&settings).unwrap();
        let mut loaded: PrintingSettings = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(loaded.active.name, "Resin");
        assert_eq!(loaded.active.fit_mm, [-0.03, 0.1, 0.2]);
        loaded.switch_profile(0);
        assert_eq!(loaded.active.bed_mm, [155., 190., 210.]);
        assert!(loaded.active.origin_center && loaded.active.apply_compensation);
        assert_eq!(loaded.active.compensation.as_ref().unwrap().holes, 0.07);
        assert_eq!(loaded.slicer_command, "slice {file}");
        loaded.reset_page();
        loaded.switch_profile(0);
        assert_eq!(loaded.active.min_wall_mm, 0.5);
        assert_eq!(loaded.active.bed_mm, [90., 80., 100.]);
    }
}
