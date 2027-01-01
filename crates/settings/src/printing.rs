//! Printer and material combinations. The active profile lives in the printing
//! settings; switching exchanges it with one of the parked profiles.
use super::{PrintCompensation, PrintingSettings};
use serde::{Deserialize, Serialize};

/// A mating fit class. Targets come only from the active profile's calibration.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FitKind {
    Press,
    Snug,
    #[default]
    Sliding,
    FreeRunning,
    PrintInPlace,
}

impl FitKind {
    pub const ALL: [Self; 5] = [
        Self::Press,
        Self::Snug,
        Self::Sliding,
        Self::FreeRunning,
        Self::PrintInPlace,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Press => "Press",
            Self::Snug => "Snug",
            Self::Sliding => "Sliding",
            Self::FreeRunning => "Free-running",
            Self::PrintInPlace => "Print-in-place",
        }
    }

    fn index(self) -> usize {
        match self {
            Self::Press => 0,
            Self::Snug => 1,
            Self::Sliding => 2,
            Self::FreeRunning => 3,
            Self::PrintInPlace => 4,
        }
    }
}

/// Measured per-side millimetres and explicit permission to use them as a target.
/// Disabled or invalid drafts are retained without becoming calibration.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FitCalibration {
    pub range_mm: [Option<f64>; 2],
    pub enabled: bool,
}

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
    /// Nominal reference allowances for press, sliding and loose fits, per side in mm.
    pub fit_mm: [f64; 3],
    /// Optional measured ranges in [`FitKind::ALL`] order; never inferred from `fit_mm`.
    pub fit_calibration: [Option<FitCalibration>; 5],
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
            fit_calibration: Default::default(),
            apply_compensation: false,
        }
    }
}

impl PrintProfile {
    /// A calibrated per-side clearance, including negative interference limits.
    /// Missing, disabled, non-finite or reversed ranges have no target.
    pub fn fit_range(&self, kind: FitKind) -> Option<[f64; 2]> {
        let calibration = self.fit_calibration[kind.index()].as_ref()?;
        let [Some(lower), Some(upper)] = calibration.range_mm else {
            return None;
        };
        (calibration.enabled && lower.is_finite() && upper.is_finite() && lower <= upper)
            .then_some([lower, upper])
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
    fn calibrated(range_mm: [f64; 2]) -> Option<FitCalibration> {
        Some(FitCalibration {
            range_mm: range_mm.map(Some),
            enabled: true,
        })
    }

    #[test]
    fn legacy_printer_and_calibration_survive_switches_and_restart() {
        let mut settings: PrintingSettings=serde_json::from_str(r#"{"bed_mm":[155,190,210],"origin_center":true,"compensation":{"scale":[1.02,1.01,1.0],"holes":0.07},"apply_compensation":true,"slicer_command":"slice {file}"}"#).unwrap();
        for kind in FitKind::ALL {
            assert_eq!(settings.active.fit_range(kind), None);
        }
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

    #[test]
    fn measured_fit_ranges_follow_profiles_through_copy_switch_reset_and_restart() {
        let mut settings = PrintingSettings::default();
        let measured = [
            [-0.08, -0.02],
            [-0.01, 0.04],
            [0.08, 0.16],
            [0.2, 0.3],
            [0.35, 0.5],
        ];
        settings.active.fit_calibration = measured.map(calibrated);
        assert!(settings.name_profile("PLA calibrated", false));
        assert!(settings.name_profile("PETG uncalibrated", true));
        settings.active.fit_calibration = Default::default();
        let bytes = serde_json::to_vec(&settings).unwrap();
        let mut loaded: PrintingSettings = serde_json::from_slice(&bytes).unwrap();
        for kind in FitKind::ALL {
            assert_eq!(loaded.active.fit_range(kind), None);
        }
        loaded.switch_profile(0);
        assert_eq!(loaded.active.name, "PLA calibrated");
        for (kind, expected) in FitKind::ALL.into_iter().zip(measured) {
            assert_eq!(loaded.active.fit_range(kind), Some(expected));
        }
        loaded.reset_page();
        for kind in FitKind::ALL {
            assert_eq!(loaded.active.fit_range(kind), None);
        }
        loaded.switch_profile(0);
        assert_eq!(loaded.active.name, "PETG uncalibrated");
    }

    #[test]
    fn invalid_or_disabled_fit_calibration_never_provides_a_target_after_restart() {
        let cases = [
            (None, None),
            (Some(FitCalibration::default()), None),
            (
                Some(FitCalibration {
                    enabled: true,
                    ..Default::default()
                }),
                None,
            ),
            (
                Some(FitCalibration {
                    range_mm: [Some(-0.1), Some(0.1)],
                    enabled: false,
                }),
                None,
            ),
            (calibrated([0.2, 0.1]), None),
            (calibrated([f64::NAN, 0.1]), None),
            (calibrated([-0.1, f64::NAN]), None),
            (calibrated([f64::NEG_INFINITY, 0.1]), None),
            (calibrated([-0.1, f64::INFINITY]), None),
            (calibrated([-0.04, -0.02]), Some([-0.04, -0.02])),
            (calibrated([0.0, 0.0]), Some([0.0, 0.0])),
        ];
        for kind in FitKind::ALL {
            for (calibration, expected) in &cases {
                let mut profile = PrintProfile::default();
                profile.fit_calibration[kind.index()] = calibration.clone();
                assert_eq!(profile.fit_range(kind), *expected);
                let bytes = serde_json::to_vec(&profile).unwrap();
                let loaded: PrintProfile = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(loaded.fit_range(kind), *expected);
            }
        }
        let missing_limits: FitCalibration = serde_json::from_str(r#"{"enabled":true}"#).unwrap();
        let null_limits: FitCalibration =
            serde_json::from_str(r#"{"range_mm":[null,0.1],"enabled":true}"#).unwrap();
        let mut incomplete = PrintProfile::default();
        incomplete.fit_calibration[FitKind::Press.index()] = Some(FitCalibration::default());
        let bytes = serde_json::to_vec(&incomplete).unwrap();
        let loaded: PrintProfile = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(incomplete, loaded);
        for calibration in [missing_limits, null_limits] {
            let mut profile = PrintProfile::default();
            profile.fit_calibration[FitKind::Sliding.index()] = Some(calibration);
            assert_eq!(profile.fit_range(FitKind::Sliding), None);
        }
    }
}
