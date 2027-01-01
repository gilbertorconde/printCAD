//! Display-only scalar ramps; measurement values and tolerance bounds stay in their source units.

use core_document::ScalarMap;
use settings::VisualMode;
use std::sync::{Arc, LazyLock};

struct Palette {
    sequential: Arc<[[f32; 3]]>,
    signed: Arc<[[f32; 3]]>,
    constant: Arc<[[f32; 3]]>,
    negative: [f32; 3],
    positive: [f32; 3],
    under: [f32; 3],
    over: [f32; 3],
    missing: [f32; 3],
}

const fn rgb(hex: u32) -> [f32; 3] {
    [
        ((hex >> 16) & 255) as f32 / 255.0,
        ((hex >> 8) & 255) as f32 / 255.0,
        (hex & 255) as f32 / 255.0,
    ]
}

impl Palette {
    fn new(
        sequential: [u32; 5],
        negative: [f32; 3],
        positive: [f32; 3],
        under: u32,
        over: u32,
    ) -> Self {
        Self {
            sequential: Arc::from(sequential.map(rgb)),
            // Complementary endpoints meet at neutral grey at zero, including
            // when a signed range has unequal negative and positive extents.
            signed: Arc::from([negative, [0.5; 3], positive]),
            constant: Arc::from([positive; 2]),
            negative,
            positive,
            under: rgb(under),
            over: rgb(over),
            missing: rgb(0x303030),
        }
    }
}

fn palette(mode: VisualMode) -> &'static Palette {
    static COLOR_VISION: LazyLock<Palette> = LazyLock::new(|| {
        Palette::new(
            [0x440154, 0x3b528b, 0x21918c, 0x5ec962, 0xfde725],
            [0.05, 0.25, 0.90],
            [0.95, 0.75, 0.10],
            0x200038,
            0xff8000,
        )
    });
    static HIGH_CONTRAST: LazyLock<Palette> = LazyLock::new(|| {
        Palette::new(
            [0x180b35, 0x174a90, 0x0089a0, 0xf4ca30, 0xfff5c0],
            [0.02, 0.10, 0.35],
            [0.98, 0.90, 0.65],
            0x000000,
            0xffffff,
        )
    });
    match mode {
        VisualMode::ColorVision => &COLOR_VISION,
        VisualMode::HighContrast => &HIGH_CONTRAST,
        VisualMode::Standard => unreachable!("standard maps keep their source palette"),
    }
}

/// Adapt only display colours, retaining measurement, band and tolerance semantics.
pub(super) fn adapt(map: &mut ScalarMap, mode: VisualMode) {
    if mode == VisualMode::Standard {
        return;
    }
    let palette = palette(mode);
    let constant = map
        .ramp
        .first()
        .is_some_and(|first| map.ramp.iter().all(|stop| stop == first));
    let [low, high] = map.range;
    if constant {
        let source = map.ramp[0];
        if map.under == source {
            map.under = palette.positive;
        } else {
            map.under = palette.under;
        }
        if map.over == source {
            map.over = palette.positive;
        } else {
            map.over = palette.over;
        }
        map.ramp = Arc::clone(&palette.constant);
    } else if low < 0.0 && high > 0.0 {
        map.ramp = if low == -high {
            Arc::clone(&palette.signed)
        } else {
            let extent = low.abs().max(high);
            let endpoint = |value: f32| {
                let t = value / extent;
                let extreme = if t < 0.0 {
                    palette.negative
                } else {
                    palette.positive
                };
                std::array::from_fn(|c| 0.5 + t.abs() * (extreme[c] - 0.5))
            };
            Arc::from([endpoint(low), endpoint(high)])
        };
        map.under = palette.negative;
        map.over = palette.positive;
    } else {
        map.ramp = Arc::clone(&palette.sequential);
        map.under = palette.under;
        map.over = palette.over;
    }
    map.none = palette.missing;
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_document::{BodyId, MapLegend};

    fn map(range: [f32; 2]) -> ScalarMap {
        ScalarMap {
            body: BodyId(uuid::Uuid::nil()),
            values: Arc::from([-3.0, -0.1, 0.0, 0.1, 3.0]),
            revision: 17,
            range,
            bands: 7,
            ramp: Arc::from([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]),
            under: [0.2, 0.0, 0.0],
            over: [0.0, 0.2, 0.0],
            none: [0.4; 3],
            legend: MapLegend {
                title: "Deviation".into(),
                unit: "mm".into(),
                tolerance: Some((-0.1, 0.1)),
                histogram: vec![1, 3, 1],
                stats: vec![("RMS".into(), "0.05 mm".into())],
            },
        }
    }

    #[test]
    fn standard_keeps_the_complete_source_map() {
        let mut map = map([-1.0, 1.0]);
        let before = map.clone();
        adapt(&mut map, VisualMode::Standard);
        assert_eq!(map, before);
        assert!(Arc::ptr_eq(&map.ramp, &before.ramp));
    }

    #[test]
    fn accessible_modes_preserve_measurements_and_classify_special_samples() {
        for mode in [VisualMode::ColorVision, VisualMode::HighContrast] {
            for range in [[0.0, 1.0], [-1.0, 1.0], [-2.0, 1.0]] {
                let mut map = map(range);
                let before = map.clone();
                adapt(&mut map, mode);
                assert_eq!(map.body, before.body);
                assert_eq!(map.revision, before.revision);
                assert!(Arc::ptr_eq(&map.values, &before.values));
                assert_eq!(map.range, before.range);
                assert_eq!(map.bands, before.bands);
                assert_eq!(map.legend, before.legend);
                assert_ne!(map.ramp, before.ramp);
                assert_eq!(map.colour(f32::NEG_INFINITY), map.under);
                assert_eq!(map.colour(f32::INFINITY), map.over);
                assert_eq!(map.colour(f32::NAN), map.none);
                assert_ne!(map.none, map.under);
                assert_ne!(map.none, map.over);
                assert_ne!(map.under, map.over);
                if range[0] < 0.0 {
                    map.bands = 0;
                    let zero = map.colour(0.0);
                    assert!(zero.iter().all(|c| (*c - 0.5).abs() < 1e-6));
                    let negative = map.colour(range[0]);
                    let positive = map.colour(range[1]);
                    assert!(negative[2] > negative[0]);
                    assert!(positive[0] > positive[2]);
                    assert_ne!(zero, map.none);
                }
            }
        }
    }

    #[test]
    fn fixed_ramps_are_shared_and_constant_maps_stay_constant() {
        for mode in [VisualMode::ColorVision, VisualMode::HighContrast] {
            for range in [[0.0, 1.0], [-1.0, 1.0]] {
                let mut a = map(range);
                let mut b = a.clone();
                adapt(&mut a, mode);
                adapt(&mut b, mode);
                assert!(Arc::ptr_eq(&a.ramp, &b.ramp));
            }
            let mut map = map([0.0, 1.0]);
            let marked = [1.0, 0.0, 0.0];
            map.ramp = Arc::from([marked; 2]);
            map.under = marked;
            map.over = marked;
            adapt(&mut map, mode);
            assert_eq!(map.colour(0.0), map.colour(1.0));
            assert_eq!(map.under, map.colour(0.0));
            assert_eq!(map.over, map.colour(1.0));
            assert_ne!(map.none, map.colour(0.0));
        }
    }
}
