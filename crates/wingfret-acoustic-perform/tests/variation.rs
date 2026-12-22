//! The variation arithmetic on its own: bounds, mean, independence and repeatability.

use wingfret_acoustic_perform::variation::{Captured, POSITION_M, STIFFNESS, STRENGTH_DB};

fn at(amount: f32, seed: u64, epoch: u64, index: u64) -> Captured {
    Captured { amount, seed, epoch, index }
}

fn db(gain: f32) -> f32 {
    20.0 * gain.log10()
}

#[test]
fn zero_amount_changes_nothing_exactly() {
    for index in 0..1000 {
        let v = at(0.0, 67, 3, index);
        assert_eq!(v.strength_gain(), 1.0);
        assert_eq!(v.stiffness_offset(), 0.0);
        assert_eq!(v.position_offset_m(0), 0.0);
    }
    assert_eq!(Captured::NONE.strength_gain(), 1.0);
}

#[test]
fn every_value_stays_inside_its_bound_and_scales_with_the_amount() {
    for amount in [0.25f32, 1.0] {
        for seed in [0u64, 67, u64::MAX] {
            for index in 0..20_000 {
                let v = at(amount, seed, 0, index);
                assert!(db(v.strength_gain()).abs() <= amount * STRENGTH_DB + 1e-4);
                assert!(v.stiffness_offset().abs() <= amount * STIFFNESS);
                for member in 0..12 {
                    assert!(v.position_offset_m(member).abs() <= amount * POSITION_M);
                }
                let full = at(1.0, seed, 0, index);
                assert!((v.stiffness_offset() - amount * full.stiffness_offset()).abs() < 1e-7);
            }
        }
    }
}

#[test]
fn the_mean_is_zero_and_the_spread_is_that_of_a_triangle() {
    let n = 100_000u64;
    for seed in [1u64, 67, 0xDEAD_BEEF] {
        let (mut db_sum, mut stiff, mut pos, mut db_sq) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
        for index in 0..n {
            let v = at(1.0, seed, 0, index);
            let d = f64::from(db(v.strength_gain()));
            db_sum += d;
            db_sq += d * d;
            stiff += f64::from(v.stiffness_offset());
            pos += f64::from(v.position_offset_m(3));
        }
        let n = n as f64;
        assert!((db_sum / n).abs() < 0.01, "strength mean {} dB", db_sum / n);
        assert!((stiff / n).abs() < 0.001, "stiffness mean {}", stiff / n);
        assert!((pos / n).abs() < 0.0001, "position mean {} m", pos / n);
        // A triangle on -a..a has standard deviation a / sqrt(6).
        let sd = (db_sq / n).sqrt();
        let want = f64::from(STRENGTH_DB) / 6f64.sqrt();
        assert!((sd / want - 1.0).abs() < 0.02, "strength spread {sd} dB against {want}");
    }
}

#[test]
fn the_same_inputs_give_the_same_values_and_any_other_input_gives_others() {
    let v = at(1.0, 67, 5, 40);
    assert_eq!(v.strength_gain(), at(1.0, 67, 5, 40).strength_gain());
    assert_eq!(v.position_offset_m(2), at(1.0, 67, 5, 40).position_offset_m(2));
    for other in [at(1.0, 68, 5, 40), at(1.0, 67, 6, 40), at(1.0, 67, 5, 41)] {
        assert_ne!(v.strength_gain(), other.strength_gain());
        assert_ne!(v.stiffness_offset(), other.stiffness_offset());
        assert_ne!(v.position_offset_m(2), other.position_offset_m(2));
    }
    // The two strings of a pair: one strength and stiffness, two positions.
    assert_ne!(v.position_offset_m(2), v.position_offset_m(3));
}

#[test]
fn successive_strikes_and_the_three_quantities_do_not_follow_each_other() {
    let n = 50_000u64;
    let corr = |a: &dyn Fn(u64) -> f64, b: &dyn Fn(u64) -> f64| {
        let (mut ab, mut aa, mut bb) = (0.0, 0.0, 0.0);
        for i in 0..n {
            let (x, y) = (a(i), b(i));
            ab += x * y;
            aa += x * x;
            bb += y * y;
        }
        ab / (aa * bb).sqrt()
    };
    let strength = |i: u64| f64::from(db(at(1.0, 67, 0, i).strength_gain()));
    let stiffness = |i: u64| f64::from(at(1.0, 67, 0, i).stiffness_offset());
    let position = |i: u64| f64::from(at(1.0, 67, 0, i).position_offset_m(0));
    let partner = |i: u64| f64::from(at(1.0, 67, 0, i).position_offset_m(1));
    let next = |i: u64| strength(i + 1);
    for (what, c) in [
        ("next strike", corr(&strength, &next)),
        ("strength and stiffness", corr(&strength, &stiffness)),
        ("strength and position", corr(&strength, &position)),
        ("the two strings of a pair", corr(&position, &partner)),
    ] {
        assert!(c.abs() < 0.02, "{what}: correlation {c}");
    }
    // No two successive strikes are the same.
    assert!((0..n).all(|i| strength(i) != strength(i + 1)));
}
