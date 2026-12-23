#![allow(clippy::unwrap_used, clippy::panic)]

use harness_cutting::{
    chip_load_mm, cutting_power_kw, edge_power_kw, feed_per_tooth_for_chip_thickness_mm,
    feed_rate_mm_min, material_removal_rate_cm3_min, max_chip_thickness_mm, mean_chip_thickness_mm,
    mean_tangential_force_n, peak_cutting_forces_n, peak_edge_forces_n, peak_tangential_force_n,
    second_moment_of_area_mm4, side_power_kw, spindle_speed_rpm, spindle_torque_n_m,
    surface_speed_m_min, tip_deflection_mm, torque_at_power_n_m, AxialCut, CutMetrics,
    CuttingError, EdgeLength, MillingCut, SpecificCuttingForce, ToolSection, MAX_INPUT, MIN_INPUT,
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
fn mean_chip_thickness_is_below_the_maximum() {
    // ae/D = 0.1: 0.05 * 0.2 / acos(0.8)
    close(
        mean_chip_thickness_mm(0.05, 10.0, 1.0).unwrap(),
        0.015_539_988_763_581_697,
    );
    // Slotting: 0.05 * 2 / pi
    close(
        mean_chip_thickness_mm(0.05, 10.0, 10.0).unwrap(),
        0.031_830_988_618_379_07,
    );
    assert_eq!(
        mean_chip_thickness_mm(0.05, 10.0, 10.1),
        Err(CuttingError::RadialExceedsDiameter)
    );
}

#[test]
fn handbook_cutting_force_is_corrected_to_the_chip_thickness() {
    // 800 * 0.02^-0.25 = 800 * 2.659
    let thin = SpecificCuttingForce::kienzle(800.0, 0.25, 0.02).unwrap();
    close(thin.n_mm2(), 2_127.318_358_777_995_4);
    // kc1.1 is the value at 1 mm, and a zero exponent means no correction.
    close(
        SpecificCuttingForce::kienzle(800.0, 0.25, 1.0)
            .unwrap()
            .n_mm2(),
        800.0,
    );
    close(
        SpecificCuttingForce::kienzle(800.0, 0.0, 0.02)
            .unwrap()
            .n_mm2(),
        800.0,
    );
    for bad in [-0.1, 1.0, f64::NAN] {
        assert_eq!(
            SpecificCuttingForce::kienzle(800.0, bad, 0.02),
            Err(CuttingError::KienzleExponent)
        );
    }
    assert_eq!(
        SpecificCuttingForce::at_cut_chip_thickness(0.0),
        Err(CuttingError::NotPositive("specific cutting force"))
    );

    // The corrected value raises power by the same 2.659.
    let handbook = SpecificCuttingForce::at_cut_chip_thickness(800.0).unwrap();
    close(
        cutting_power_kw(15.0, thin).unwrap() / cutting_power_kw(15.0, handbook).unwrap(),
        2.659_147_948_472_494_2,
    );
}

#[test]
fn removal_rate_power_force_and_torque() {
    // 1 mm * 10 mm * 1500 mm/min = 15 000 mm^3/min
    let rate = material_removal_rate_cm3_min(1.0, 10.0, 1_500.0).unwrap();
    close(rate, 15.0);
    // 250 mm^3/s * 800 N/mm^2 = 200 W
    let kc = SpecificCuttingForce::at_cut_chip_thickness(800.0).unwrap();
    let power = cutting_power_kw(rate, kc).unwrap();
    close(power, 0.2);
    // 200 W / (314.159 m/min / 60) = 38.197 N
    let speed = surface_speed_m_min(10.0, 10_000.0).unwrap();
    let mean = mean_tangential_force_n(power, speed).unwrap();
    close(mean, 38.197_186_342_054_88);
    // 38.197 N * 5 mm = 0.191 N.m, the same as 200 W / (10 000 rev/min in rad/s)
    let torque = spindle_torque_n_m(mean, 10.0).unwrap();
    close(torque, 0.190_985_931_710_274_4);
    close(
        torque,
        200.0 / (10_000.0 * 2.0 * std::f64::consts::PI / 60.0),
    );
}

#[test]
fn peak_force_is_several_times_the_revolution_average() {
    // Same cut: 800 N/mm^2 * 10 mm * 0.03 mm = 240 N against a 38.2 N mean.
    let kc = SpecificCuttingForce::at_cut_chip_thickness(800.0).unwrap();
    let h_max = max_chip_thickness_mm(0.05, 10.0, 1.0).unwrap();
    let peak = peak_tangential_force_n(kc, 10.0, h_max).unwrap();
    close(peak, 240.0);
    let mean = mean_tangential_force_n(0.2, surface_speed_m_min(10.0, 10_000.0).unwrap()).unwrap();
    assert!(peak > 6.0 * mean);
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
    close(metrics.mean_chip_thickness_mm, 0.015_539_988_763_581_697);
    close(metrics.material_removal_rate_cm3_min, 15.0);

    let json = serde_json::to_string(&cut).unwrap();
    assert_eq!(serde_json::from_str::<MillingCut>(&json).unwrap(), cut);
    let json = serde_json::to_string(&metrics).unwrap();
    // serde_json's default float parser may be one ulp off.
    let read: CutMetrics = serde_json::from_str(&json).unwrap();
    close(read.surface_speed_m_min, metrics.surface_speed_m_min);
    close(read.chip_load_mm, metrics.chip_load_mm);
    close(read.max_chip_thickness_mm, metrics.max_chip_thickness_mm);
    close(read.mean_chip_thickness_mm, metrics.mean_chip_thickness_mm);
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
        CuttingError::NotPositive("force").to_string(),
        "force must be finite and greater than zero"
    );
}

fn usable(result: Result<f64, CuttingError>) {
    let value = result.unwrap();
    if !value.is_finite() || value <= 0.0 {
        panic!("expected a finite value above zero, got {value}");
    }
}

#[test]
fn inputs_outside_the_declared_range_are_refused_not_miscomputed() {
    // Each of these once gave a false overflow or a silent 0.0.
    assert_eq!(
        surface_speed_m_min(1e308, 1.0),
        Err(CuttingError::OutOfRange("tool diameter"))
    );
    assert_eq!(
        chip_load_mm(1e308, 2, 1e308),
        Err(CuttingError::OutOfRange("feed rate"))
    );
    assert_eq!(
        feed_rate_mm_min(f64::MAX, 4, 10.0),
        Err(CuttingError::OutOfRange("chip load"))
    );
    assert_eq!(
        material_removal_rate_cm3_min(1e-200, 1e-200, 1e300),
        Err(CuttingError::OutOfRange("radial engagement"))
    );
    assert_eq!(
        max_chip_thickness_mm(0.25, 1e200, 1e-200),
        Err(CuttingError::OutOfRange("tool diameter"))
    );
    assert_eq!(
        feed_per_tooth_for_chip_thickness_mm(f64::MAX, 10.0, 1.0),
        Err(CuttingError::OutOfRange("chip thickness"))
    );
    assert_eq!(
        second_moment_of_area_mm4(1e77),
        Err(CuttingError::OutOfRange("section diameter"))
    );
    let section = |length_mm| ToolSection {
        length_mm,
        diameter_mm: 10.0,
    };
    assert_eq!(
        tip_deflection_mm(1e308, 1e306, &[section(1.0)]),
        Err(CuttingError::OutOfRange("force"))
    );
    assert_eq!(
        tip_deflection_mm(1e-300, 200.0, &[section(1e105)]),
        Err(CuttingError::OutOfRange("force"))
    );
    assert_eq!(
        surface_speed_m_min(MAX_INPUT * 1.000_001, 1.0),
        Err(CuttingError::OutOfRange("tool diameter"))
    );
    assert_eq!(
        surface_speed_m_min(MIN_INPUT * 0.999_999, 1.0),
        Err(CuttingError::OutOfRange("tool diameter"))
    );
}

#[test]
fn every_corner_of_the_input_range_gives_a_usable_result() {
    let ends = [MIN_INPUT, MAX_INPUT];
    for a in ends {
        for b in ends {
            usable(surface_speed_m_min(a, b));
            usable(spindle_speed_rpm(a, b));
            usable(cutting_power_kw(
                a,
                SpecificCuttingForce::at_cut_chip_thickness(b).unwrap(),
            ));
            usable(mean_tangential_force_n(a, b));
            usable(spindle_torque_n_m(a, b));
            usable(SpecificCuttingForce::kienzle(a, 0.999, b).map(|kc| kc.n_mm2()));
            for flutes in [1, u32::MAX] {
                usable(chip_load_mm(a, flutes, b));
                usable(feed_rate_mm_min(a, flutes, b));
            }
            for c in ends {
                usable(material_removal_rate_cm3_min(a, b, c));
                usable(peak_tangential_force_n(
                    SpecificCuttingForce::at_cut_chip_thickness(a).unwrap(),
                    b,
                    c,
                ));
                // Radial engagement cannot exceed the diameter.
                if c <= b {
                    usable(max_chip_thickness_mm(a, b, c));
                    usable(mean_chip_thickness_mm(a, b, c));
                    usable(feed_per_tooth_for_chip_thickness_mm(a, b, c));
                }
                for d in ends {
                    let section = ToolSection {
                        length_mm: c,
                        diameter_mm: d,
                    };
                    usable(tip_deflection_mm(a, b, &[section, section]));
                }
            }
        }
        usable(second_moment_of_area_mm4(a));
    }
}

#[test]
fn a_cut_with_every_field_in_range_is_not_refused_for_its_derived_chip_load() {
    let cut = MillingCut {
        tool_diameter_mm: 10.0,
        flutes: 1,
        spindle_rpm: 10.0,
        feed_mm_min: MIN_INPUT,
        radial_engagement_mm: 1.0,
        axial_depth_mm: 1.0,
    };
    // 1e-9 / 10 = 1e-10 mm, below the input range.
    let metrics = cut.metrics().unwrap();
    close(metrics.chip_load_mm / 1e-10, 1.0);
    close(metrics.max_chip_thickness_mm / 6e-11, 1.0);
    close(metrics.mean_chip_thickness_mm / 1e-10, 0.2 / 0.8_f64.acos());

    let fast = MillingCut {
        feed_mm_min: MAX_INPUT,
        spindle_rpm: MIN_INPUT,
        ..cut
    };
    // 1e9 / 1e-9 = 1e18 mm, above the input range.
    close(fast.metrics().unwrap().max_chip_thickness_mm / 6e17, 1.0);
}

#[test]
fn a_short_thin_section_behind_a_long_stiff_one_still_bends() {
    let tip = ToolSection {
        length_mm: MAX_INPUT,
        diameter_mm: MAX_INPUT,
    };
    let holder_end = ToolSection {
        length_mm: MIN_INPUT,
        diameter_mm: MIN_INPUT,
    };
    // The thin section adds F / (3E) * 3 * near^2 * length / I
    // = 1e-9 / 3e12 * 3e9 / (pi * 1e-36 / 64) = 2.037e25 mm.
    let both = tip_deflection_mm(MIN_INPUT, MAX_INPUT, &[tip, holder_end]).unwrap();
    close(both / 2.037_183_271_576_26e25, 1.0);
    let alone = tip_deflection_mm(MIN_INPUT, MAX_INPUT, &[tip]).unwrap();
    close(alone / 6.790_610_905_254_201e-30, 1.0);
}

#[test]
fn mean_chip_thickness_is_accurate_at_both_ends_of_engagement() {
    // Just under full slotting: 2r / acos(1 - 2r) stays at 2 / pi.
    let near_slot = mean_chip_thickness_mm(1.0, 1.0, 1.0_f64.next_down()).unwrap();
    assert!((near_slot - 0.636_619_776_637_949_9).abs() < 1e-12);
    // Tiny engagement: 2r / (2 * sqrt(r)) = sqrt(r) = 1e-9.
    close(
        mean_chip_thickness_mm(1.0, MAX_INPUT, MIN_INPUT).unwrap() / 1e-9,
        1.0,
    );
    // The two forms of the angle agree where they meet.
    let below = mean_chip_thickness_mm(1.0, 4.0, 1.0_f64.next_down()).unwrap();
    let at = mean_chip_thickness_mm(1.0, 4.0, 1.0).unwrap();
    assert!((below - at).abs() < 1e-12);
}

#[test]
fn kienzle_at_max_and_tooth_passing_frequency_match_closed_forms() {
    use harness_cutting::tooth_passing_frequency_hz;

    let h_max = max_chip_thickness_mm(0.05, 10.0, 1.0).unwrap();
    let h_m = mean_chip_thickness_mm(0.05, 10.0, 1.0).unwrap();
    let kc_max = SpecificCuttingForce::kienzle_at_max(800.0, 0.25, h_max).unwrap();
    let kc_mean = SpecificCuttingForce::kienzle(800.0, 0.25, h_m).unwrap();
    close(kc_max.n_mm2(), 800.0 * h_max.powf(-0.25));
    // Evaluating kc at h_max is lower than kc(h_m), avoiding overstating peak force.
    assert!(kc_max.n_mm2() < kc_mean.n_mm2());

    // 4 flutes at 12,000 rpm => 800 Hz tooth-passing frequency.
    close(tooth_passing_frequency_hz(4, 12_000.0).unwrap(), 800.0);
    assert_eq!(
        tooth_passing_frequency_hz(0, 10_000.0),
        Err(CuttingError::NoFlutes)
    );
}

/// One cut with a constant specific force, so the peak has a closed form.
#[test]
fn peak_cutting_forces_model_multi_tooth_engagement_radial_and_ploughing() {
    // 3-flute 10% radial: only 1 tooth engaged -> matches single-tooth peak_tangential_force_n.
    let single = MillingCut {
        tool_diameter_mm: 10.0,
        flutes: 3,
        spindle_rpm: 10_000.0,
        feed_mm_min: 1_500.0,
        radial_engagement_mm: 1.0,
        axial_depth_mm: 10.0,
    };
    let f1 = peak_cutting_forces_n(&single, 800.0, 0.0, 0.4, None).unwrap();
    assert_eq!(f1.teeth_engaged_max, 1);
    close(f1.tangential_n, 240.0);
    close(f1.radial_n, 96.0);
    close(f1.resultant_n, 240.0_f64.hypot(96.0));

    // 4-flute full slot (phi_e = pi, phi_p = pi/2): 2 teeth simultaneously at
    // pi/4 & 3pi/4 give sum(sin) = sqrt(2) * fz. Chip term: 800 * 10 * 0.05 *
    // sqrt(2) = 400 * sqrt(2); edge term: 15 * 10 * 2 = 300 N.
    let slot = MillingCut {
        flutes: 4,
        feed_mm_min: 2_000.0, // fz = 0.05 mm
        radial_engagement_mm: 10.0,
        ..single
    };
    let f_slot = peak_cutting_forces_n(&slot, 800.0, 0.0, 0.35, Some(15.0)).unwrap();
    assert_eq!(f_slot.teeth_engaged_max, 2);
    let expected_ft = 400.0 * 2.0_f64.sqrt() + 300.0;
    close(f_slot.tangential_n, expected_ft);
    close(f_slot.radial_n, expected_ft * 0.35);

    // Without the edge force the two teeth of a 4-flute slot, a quarter turn
    // apart, load the tool by 400 N along the feed's normal at every
    // rotation: F * sin + F * cos squared and summed is constant.
    let plain = peak_cutting_forces_n(&slot, 800.0, 0.0, 0.0, None).unwrap();
    close(plain.resultant_n, 400.0);

    assert_eq!(
        peak_cutting_forces_n(&slot, 800.0, 0.0, -0.1, None),
        Err(CuttingError::Negative("radial-to-tangential ratio"))
    );
    assert_eq!(
        peak_cutting_forces_n(&slot, 800.0, 0.0, 0.3, Some(-1.0)),
        Err(CuttingError::Negative("edge force"))
    );
    assert_eq!(
        peak_cutting_forces_n(&slot, 800.0, 1.0, 0.3, None),
        Err(CuttingError::KienzleExponent)
    );
}

/// Every tooth cutting has its own chip thickness, so its own specific
/// force. The figures were worked out apart from this crate, by turning the
/// cutter through 40 000 steps and summing each tooth: a 5 mm deep cut at
/// 0.05 mm a tooth in kc1.1 750 N/mm^2.
#[test]
fn peak_cutting_forces_price_every_tooth_at_its_own_chip() {
    for (flutes, ae, mc, edge, tangential, resultant) in [
        // At its own chip a thin one costs more: pricing both teeth of a
        // 3-flute slot at the thickest chip gave 373 N.
        (3, 10.0, 0.23, 0.0, 438.00, 395.67),
        (3, 10.0, 0.4, 0.0, 820.02, 658.43),
        (4, 10.0, 0.23, 0.0, 571.97, 428.50),
        (4, 10.0, 0.23, 20.0, 771.97, 578.33),
        (6, 5.0, 0.23, 0.0, 592.46, 549.72),
        (10, 3.0, 0.4, 0.0, 1002.92, 1012.22),
    ] {
        let cut = MillingCut {
            tool_diameter_mm: 10.0,
            flutes,
            spindle_rpm: 10_000.0,
            feed_mm_min: 0.05 * 10_000.0 * f64::from(flutes),
            radial_engagement_mm: ae,
            axial_depth_mm: 5.0,
        };
        let peak = peak_cutting_forces_n(&cut, 750.0, mc, 0.35, Some(edge)).unwrap();
        for (found, expected) in [
            (peak.tangential_n, tangential),
            (peak.resultant_n, resultant),
        ] {
            assert!(
                (found / expected - 1.0).abs() < 2e-4,
                "{flutes} flutes, ae {ae}, mc {mc}, edge {edge}: {found} against {expected}"
            );
        }
    }
}

/// The edge force is spent at the surface speed on every tooth in the cut.
#[test]
fn edge_power_is_the_mean_edge_force_at_the_surface_speed() {
    // A slot with 4 flutes has 4 * pi / (2 pi) = 2 teeth in the cut on
    // average: 20 N/mm * 10 mm * 2 = 400 N at 314.159 m/min = 2.0944 kW.
    let slot = MillingCut {
        tool_diameter_mm: 10.0,
        flutes: 4,
        spindle_rpm: 10_000.0,
        feed_mm_min: 2_000.0,
        radial_engagement_mm: 10.0,
        axial_depth_mm: 10.0,
    };
    close(
        edge_power_kw(&slot, 20.0).unwrap(),
        400.0 * 314.159_265_358_979_3 / 60_000.0,
    );
    close(edge_power_kw(&slot, 0.0).unwrap(), 0.0);
    // Half the diameter in the cut is a quarter turn: half the power.
    let half = MillingCut {
        radial_engagement_mm: 5.0,
        ..slot
    };
    close(
        edge_power_kw(&half, 20.0).unwrap(),
        200.0 * 314.159_265_358_979_3 / 60_000.0,
    );
    assert_eq!(
        edge_power_kw(&slot, -1.0),
        Err(CuttingError::Negative("edge force"))
    );
}

/// A 45 degree edge takes a chip `sin 45` as thick on an edge `1 / sin 45` as
/// long as a straight side of the same height does.
#[test]
fn a_leaning_edge_is_priced_at_its_own_chip_and_length() {
    let cut = MillingCut {
        tool_diameter_mm: 10.0,
        flutes: 2,
        spindle_rpm: 10_000.0,
        feed_mm_min: 1_000.0,
        radial_engagement_mm: 5.0,
        axial_depth_mm: 1.0,
    };
    let straight = EdgeLength {
        radius_mm: 5.0,
        height_mm: 1.0,
        length_mm: 1.0,
    };
    let leaning = EdgeLength {
        length_mm: 2.0_f64.sqrt(),
        ..straight
    };
    let sine = 0.5_f64.sqrt();
    let (kc, mc, ratio) = (1_500.0, 0.25, 0.4);
    let power = |edges: &[EdgeLength], edge| side_power_kw(&cut, edges, kc, mc, edge).unwrap();
    let peak = |edges: &[EdgeLength], edge| {
        peak_edge_forces_n(&cut, edges, kc, mc, ratio, Some(edge)).unwrap()
    };
    // The chip and the edge force on their own.
    close(
        power(&[leaning], 0.0),
        power(&[straight], 0.0) * sine.powf(-mc),
    );
    let edge_only = |edges: &[EdgeLength]| power(edges, 20.0) - power(edges, 0.0);
    close(edge_only(&[leaning]), edge_only(&[straight]) / sine);
    close(edge_only(&[straight]), edge_power_kw(&cut, 20.0).unwrap());

    // One tooth at a time over a quarter turn: the force is greatest at the
    // end, where the chip is a whole tooth's feed, 0.05 mm, times the sine.
    let found = peak(&[leaning], 20.0);
    let chip = 0.05 * sine;
    let tangential = 2.0_f64.sqrt() * (kc * chip.powf(1.0 - mc) + 20.0);
    close(found.tangential_n, tangential);
    // The rest of the force square to the edge pushes along the tool.
    close(found.radial_n, tangential * ratio * sine);
    close(
        found.resultant_n,
        tangential.hypot(tangential * ratio * sine),
    );
    // Two lengths are the sum of each, and one height in two is the same.
    let halves = [EdgeLength {
        height_mm: 0.5,
        length_mm: 0.5,
        ..straight
    }; 2];
    close(power(&halves, 20.0), power(&[straight], 20.0));
    close(
        peak(&halves, 20.0).resultant_n,
        peak(&[straight], 20.0).resultant_n,
    );
    close(
        power(&[straight, leaning], 20.0),
        power(&[straight], 20.0) + power(&[leaning], 20.0),
    );

    // A length nearer the axis stands less deep in the same metal: at radius 3
    // the 5 mm wide cut is 3 mm wide, and a 1.9 mm wide one passes it by.
    let inner = EdgeLength {
        radius_mm: 3.0,
        ..straight
    };
    let as_its_own_cutter = MillingCut {
        tool_diameter_mm: 6.0,
        radial_engagement_mm: 3.0,
        ..cut
    };
    let own = EdgeLength {
        radius_mm: 3.0,
        ..straight
    };
    close(
        power(&[inner], 20.0),
        side_power_kw(&as_its_own_cutter, &[own], kc, mc, 20.0).unwrap(),
    );
    let thin = MillingCut {
        radial_engagement_mm: 1.9,
        ..cut
    };
    assert_eq!(side_power_kw(&thin, &[inner], kc, mc, 20.0), Ok(0.0));
    let none = peak_edge_forces_n(&thin, &[inner], kc, mc, ratio, Some(20.0)).unwrap();
    assert_eq!(none.resultant_n, 0.0);

    let short = EdgeLength {
        length_mm: 0.9,
        ..straight
    };
    assert_eq!(
        side_power_kw(&cut, &[short], kc, mc, 0.0),
        Err(CuttingError::EdgeShorterThanItsHeight)
    );
}

/// The published drilling formula: Pc = fn * vc * D * kc / 240 000 kW.
#[test]
fn a_tool_fed_straight_down_matches_the_drilling_formula() {
    // A 10 mm two-lip 118 degree drill at 3000 rpm and 600 mm/min: 0.2 mm a
    // turn, 0.1 mm a lip, h = 0.1 * sin 59 = 0.0857 mm.
    let drill = AxialCut {
        tool_diameter_mm: 10.0,
        flutes: 2,
        spindle_rpm: 3_000.0,
        feed_mm_min: 600.0,
        lip_angle_deg: 59.0,
    };
    let kc = 1_800.0 * (0.1 * 59.0_f64.to_radians().sin()).powf(-0.25);
    let vc = std::f64::consts::PI * 10.0 * 3_000.0 / 1_000.0;
    let power = drill.power_kw(1_800.0, 0.25, 0.0).unwrap();
    close(power, 0.2 * vc * 10.0 * kc / 240_000.0);
    // Mc = Pc * 30 000 / (pi * n).
    close(
        torque_at_power_n_m(power, 3_000.0).unwrap(),
        power * 30_000.0 / (std::f64::consts::PI * 3_000.0),
    );
    for bad in [0.0, 91.0] {
        let bad = AxialCut {
            lip_angle_deg: bad,
            ..drill
        };
        assert!(bad.power_kw(1_800.0, 0.25, 0.0).is_err());
    }
}

/// The edge force of each lip acts at a mean arm of a quarter of the
/// diameter, over the lip's own length. Torques worked by hand.
#[test]
fn the_edge_force_counts_in_drilling_and_plunging() {
    for (diameter, flutes, rpm, feed, lip, chip_nm, edge_nm) in [
        // A 3-flute end mill plunged: 3 lips * 5 N/mm * 5 mm * 2.5 mm.
        (10.0, 3, 10_000.0, 300.0, 90.0, 0.811_1, 0.187_5),
        // 118 degree drills: 2 * 5 * R * R / 2 / sin 59.
        (5.0, 2, 10_000.0, 400.0, 59.0, 0.238_8, 0.036_46),
        (3.0, 2, 8_000.0, 160.0, 59.0, 0.050_4, 0.013_12),
    ] {
        let cut = AxialCut {
            tool_diameter_mm: diameter,
            flutes,
            spindle_rpm: rpm,
            feed_mm_min: feed,
            lip_angle_deg: lip,
        };
        let torque =
            |edge| torque_at_power_n_m(cut.power_kw(750.0, 0.23, edge).unwrap(), rpm).unwrap();
        assert!((torque(0.0) - chip_nm).abs() < 1e-4, "{}", torque(0.0));
        let more = torque(5.0) - torque(0.0);
        assert!((more - edge_nm).abs() < 1e-5, "{diameter}: {more}");
    }
    let cut = AxialCut {
        tool_diameter_mm: 10.0,
        flutes: 3,
        spindle_rpm: 10_000.0,
        feed_mm_min: 300.0,
        lip_angle_deg: 90.0,
    };
    assert_eq!(
        cut.power_kw(750.0, 0.23, -1.0),
        Err(CuttingError::Negative("edge force"))
    );
}

#[test]
fn timoshenko_shear_deflection_exceeds_euler_bernoulli_and_supports_multi_material() {
    use harness_cutting::{tip_deflection_with_shear_mm, MaterialToolSection};

    // Stubby 10 mm diameter, 20 mm long carbide tool (L/D = 2): shear contribution is noticeable.
    let euler = tip_deflection_mm(
        100.0,
        600.0,
        &[ToolSection {
            length_mm: 20.0,
            diameter_mm: 10.0,
        }],
    )
    .unwrap();
    let timoshenko = tip_deflection_with_shear_mm(
        100.0,
        &[MaterialToolSection {
            length_mm: 20.0,
            diameter_mm: 10.0,
            youngs_modulus_gpa: 600.0,
            poissons_ratio: 0.22,
        }],
    )
    .unwrap();
    let nu = 0.22_f64;
    let g = 600_000.0 / (2.0 * (1.0 + nu));
    let kappa = 6.0 * (1.0 + nu) / (7.0 + 6.0 * nu);
    let area = std::f64::consts::PI * 25.0;
    let expected_shear = 100.0 * 20.0 / (kappa * g * area);
    close(timoshenko, euler + expected_shear);
    // Analytical ratio for L/D = 2, nu = 0.22 is 1 + (7 + 6*0.22) / (16 * 4) = 1.13.
    assert!(timoshenko > euler * 1.12);

    // Carbide tip (600 GPa) in steel extension (210 GPa) deflects more than all-carbide.
    let hybrid = tip_deflection_with_shear_mm(
        100.0,
        &[
            MaterialToolSection {
                length_mm: 15.0,
                diameter_mm: 8.0,
                youngs_modulus_gpa: 600.0,
                poissons_ratio: 0.22,
            },
            MaterialToolSection {
                length_mm: 25.0,
                diameter_mm: 10.0,
                youngs_modulus_gpa: 210.0,
                poissons_ratio: 0.30,
            },
        ],
    )
    .unwrap();
    let all_carbide = tip_deflection_with_shear_mm(
        100.0,
        &[
            MaterialToolSection {
                length_mm: 15.0,
                diameter_mm: 8.0,
                youngs_modulus_gpa: 600.0,
                poissons_ratio: 0.22,
            },
            MaterialToolSection {
                length_mm: 25.0,
                diameter_mm: 10.0,
                youngs_modulus_gpa: 600.0,
                poissons_ratio: 0.22,
            },
        ],
    )
    .unwrap();
    assert!(hybrid > all_carbide * 2.0);

    assert_eq!(
        tip_deflection_with_shear_mm(
            100.0,
            &[MaterialToolSection {
                length_mm: 10.0,
                diameter_mm: 10.0,
                youngs_modulus_gpa: 600.0,
                poissons_ratio: 0.5,
            }],
        ),
        Err(CuttingError::PoissonsRatio)
    );
}
