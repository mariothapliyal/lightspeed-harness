#![allow(clippy::unwrap_used, clippy::panic)]

use harness_cutting::{
    chip_load_mm, cutting_power_kw, feed_per_tooth_for_chip_thickness_mm, feed_rate_mm_min,
    material_removal_rate_cm3_min, max_chip_thickness_mm, second_moment_of_area_mm4,
    spindle_speed_rpm, surface_speed_m_min, tangential_force_n, tip_deflection_mm, CutMetrics,
    CuttingError, MillingCut, ToolSection,
};

fn close(actual: f64, expected: f64) {
    let tolerance = 1e-9 * expected.abs().max(1.0);
    if (actual - expected).abs() > tolerance {
        panic!("expected {expected}, got {actual}");
    }
}

#[test]
fn surface_speed_and_spindle_speed_are_inverses() {
    // pi * 10 mm * 10 000 rev/min = 314 159.27 mm/min
    close(
        surface_speed_m_min(10.0, 10_000.0).unwrap(),
        314.159_265_358_979_3,
    );
    close(
        spindle_speed_rpm(314.159_265_358_979_3, 10.0).unwrap(),
        10_000.0,
    );
    close(
        spindle_speed_rpm(100.0, 6.0).unwrap(),
        5_305.164_769_729_845,
    );
}

#[test]
fn chip_load_and_feed_rate_are_inverses() {
    close(chip_load_mm(1_500.0, 3, 10_000.0).unwrap(), 0.05);
    close(feed_rate_mm_min(0.05, 3, 10_000.0).unwrap(), 1_500.0);
}

#[test]
fn chip_thins_below_half_diameter_engagement() {
    // ae/D = 0.1: 2 * sqrt(0.1 * 0.9) = 0.6
    close(max_chip_thickness_mm(0.05, 10.0, 1.0).unwrap(), 0.03);
    close(max_chip_thickness_mm(0.05, 10.0, 5.0).unwrap(), 0.05);
    close(max_chip_thickness_mm(0.05, 10.0, 10.0).unwrap(), 0.05);
    close(
        feed_per_tooth_for_chip_thickness_mm(0.03, 10.0, 1.0).unwrap(),
        0.05,
    );
    assert_eq!(
        max_chip_thickness_mm(0.05, 10.0, 10.1),
        Err(CuttingError::RadialExceedsDiameter)
    );
}

#[test]
fn removal_rate_power_and_force() {
    // 1 mm * 10 mm * 1500 mm/min = 15 000 mm^3/min
    let rate = material_removal_rate_cm3_min(1.0, 10.0, 1_500.0).unwrap();
    close(rate, 15.0);
    // 250 mm^3/s * 800 N/mm^2 = 200 W
    let power = cutting_power_kw(rate, 800.0).unwrap();
    close(power, 0.2);
    // 200 W / (314.159 m/min / 60) = 38.197 N
    let speed = surface_speed_m_min(10.0, 10_000.0).unwrap();
    close(
        tangential_force_n(power, speed).unwrap(),
        38.197_186_342_054_88,
    );
}

#[test]
fn cut_metrics_match_the_single_functions_and_round_trip_as_json() {
    let cut = MillingCut {
        tool_diameter_mm: 10.0,
        flutes: 3,
        spindle_rpm: 10_000.0,
        feed_mm_min: 1_500.0,
        radial_engagement_mm: 1.0,
        axial_depth_mm: 10.0,
    };
    let metrics = cut.metrics().unwrap();
    close(metrics.surface_speed_m_min, 314.159_265_358_979_3);
    close(metrics.chip_load_mm, 0.05);
    close(metrics.max_chip_thickness_mm, 0.03);
    close(metrics.material_removal_rate_cm3_min, 15.0);

    let json = serde_json::to_string(&cut).unwrap();
    assert_eq!(serde_json::from_str::<MillingCut>(&json).unwrap(), cut);
    let json = serde_json::to_string(&metrics).unwrap();
    // serde_json's default float parser may be one ulp off.
    let read: CutMetrics = serde_json::from_str(&json).unwrap();
    close(read.surface_speed_m_min, metrics.surface_speed_m_min);
    close(read.chip_load_mm, metrics.chip_load_mm);
    close(read.max_chip_thickness_mm, metrics.max_chip_thickness_mm);
    close(
        read.material_removal_rate_cm3_min,
        metrics.material_removal_rate_cm3_min,
    );

    let no_flutes = MillingCut { flutes: 0, ..cut };
    assert_eq!(no_flutes.metrics(), Err(CuttingError::NoFlutes));
}

#[test]
fn uniform_tool_deflects_as_a_plain_cantilever() {
    // I = pi * 10^4 / 64 = 490.874 mm^4
    close(
        second_moment_of_area_mm4(10.0).unwrap(),
        490.873_852_123_405_2,
    );
    // F L^3 / (3 E I) = 100 * 30^3 / (3 * 600 000 * 490.874)
    let whole = [ToolSection {
        length_mm: 30.0,
        diameter_mm: 10.0,
    }];
    let deflection = tip_deflection_mm(100.0, 600.0, &whole).unwrap();
    close(deflection, 0.003_055_775_206_611_57);

    let split = [
        ToolSection {
            length_mm: 12.0,
            diameter_mm: 10.0,
        },
        ToolSection {
            length_mm: 18.0,
            diameter_mm: 10.0,
        },
    ];
    close(tip_deflection_mm(100.0, 600.0, &split).unwrap(), deflection);
}

#[test]
fn stepped_tool_matches_the_closed_form() {
    // Tip section 10 mm long at 8 mm, then 20 mm at 10 mm, 100 N, 600 GPa:
    // F / (3 E) * (10^3 / I8 + (30^3 - 10^3) / I10)
    let sections = [
        ToolSection {
            length_mm: 10.0,
            diameter_mm: 8.0,
        },
        ToolSection {
            length_mm: 20.0,
            diameter_mm: 10.0,
        },
    ];
    let i8 = std::f64::consts::PI * 4096.0 / 64.0;
    let i10 = std::f64::consts::PI * 10_000.0 / 64.0;
    let expected = 100.0 / (3.0 * 600_000.0) * (1_000.0 / i8 + 26_000.0 / i10);
    let stepped = tip_deflection_mm(100.0, 600.0, &sections).unwrap();
    close(stepped, expected);

    let uniform = [ToolSection {
        length_mm: 30.0,
        diameter_mm: 10.0,
    }];
    assert!(stepped > tip_deflection_mm(100.0, 600.0, &uniform).unwrap());
}

#[test]
fn deflection_scales_with_force_and_the_cube_of_stickout() {
    let at = |force: f64, length_mm: f64| {
        tip_deflection_mm(
            force,
            600.0,
            &[ToolSection {
                length_mm,
                diameter_mm: 10.0,
            }],
        )
        .unwrap()
    };
    close(at(200.0, 30.0), 2.0 * at(100.0, 30.0));
    close(at(100.0, 60.0), 8.0 * at(100.0, 30.0));
}

#[test]
fn bad_input_is_refused() {
    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert_eq!(
            surface_speed_m_min(bad, 1_000.0),
            Err(CuttingError::NotPositive("tool diameter"))
        );
        assert_eq!(
            chip_load_mm(100.0, 2, bad),
            Err(CuttingError::NotPositive("spindle speed"))
        );
        assert_eq!(
            material_removal_rate_cm3_min(1.0, bad, 100.0),
            Err(CuttingError::NotPositive("axial depth"))
        );
        assert_eq!(
            tip_deflection_mm(
                10.0,
                600.0,
                &[ToolSection {
                    length_mm: bad,
                    diameter_mm: 10.0
                }]
            ),
            Err(CuttingError::NotPositive("section length"))
        );
    }
    assert_eq!(chip_load_mm(100.0, 0, 1_000.0), Err(CuttingError::NoFlutes));
    assert_eq!(
        tip_deflection_mm(10.0, 600.0, &[]),
        Err(CuttingError::NoSections)
    );
    assert_eq!(
        feed_rate_mm_min(f64::MAX, 4, 10.0),
        Err(CuttingError::Overflow("feed rate"))
    );
    assert_eq!(
        CuttingError::NotPositive("force").to_string(),
        "force must be finite and greater than zero"
    );
}
