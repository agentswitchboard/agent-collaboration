//! Border tests for exact decimal parsing, ordering, display, and JSON number encoding.

use std::cmp::Ordering;

use super::{ExactDecimal, NumberEncodeError};

#[test]
fn decimal_borders_preserve_precision_and_normalize_negative_zero() {
    // 9007199254740993 = 2^53 + 1 loses precision in f64, stays exact here.
    let big = ExactDecimal::parse("9007199254740993").expect("parse");
    let one_less = ExactDecimal::from_i64(9_007_199_254_740_992);
    let exact_i64 = ExactDecimal::from_i64(9_007_199_254_740_993);
    assert_eq!(big.cmp(&one_less), Ordering::Greater);
    assert_eq!(big, exact_i64);
    assert!(big.is_whole());
    let encoded_int = big
        .to_json_number("9007199254740993", true)
        .expect("exact integer");
    assert_eq!(encoded_int.to_string(), "9007199254740993");
    let encoded_num = big
        .to_json_number("9007199254740993", false)
        .expect("exact number");
    assert_eq!(encoded_num.to_string(), "9007199254740993");

    // 0.1 matches f64 bound 0.1 exactly and serializes as 0.1.
    let tenth = ExactDecimal::parse("0.1").expect("parse 0.1");
    let tenth_bound = ExactDecimal::from_finite_f64(0.1).expect("f64 0.1");
    assert_eq!(tenth, tenth_bound);
    assert_eq!(tenth_bound.to_string(), "0.1");
    assert!(!tenth.is_whole());
    assert_eq!(
        tenth.to_json_number("0.1", false).expect("0.1").to_string(),
        "0.1"
    );
    let tiny_above = ExactDecimal::parse("0.100000000000000001").expect("tiny above");
    assert_eq!(tiny_above.cmp(&tenth_bound), Ordering::Greater);

    // -0 and -0.0 normalize to 0.
    let neg_zero = ExactDecimal::parse("-0").expect("-0");
    let neg_zero_dot = ExactDecimal::parse("-0.0").expect("-0.0");
    let pos_zero = ExactDecimal::parse("0").expect("0");
    let f64_neg_zero = ExactDecimal::from_finite_f64(-0.0).expect("f64 -0.0");
    assert_eq!(neg_zero, pos_zero);
    assert_eq!(neg_zero_dot, pos_zero);
    assert_eq!(f64_neg_zero, pos_zero);
    assert_eq!(f64_neg_zero.to_string(), "0");
    assert_eq!(
        neg_zero_dot
            .to_json_number("-0.0", true)
            .expect("zero int")
            .to_string(),
        "0"
    );
    assert_eq!(
        neg_zero_dot
            .to_json_number("-0.0", false)
            .expect("zero num")
            .to_string(),
        "0"
    );

    // 40-digit integers compare without overflow and refuse silent rounding on integer fields.
    let forty_nines = "9".repeat(40);
    let huge = ExactDecimal::parse(&forty_nines).expect("40 digits");
    let i64_max = ExactDecimal::from_i64(i64::MAX);
    assert_eq!(huge.cmp(&i64_max), Ordering::Greater);
    assert_eq!(
        huge.to_json_number(&forty_nines, true),
        Err(NumberEncodeError::IntegerOutOfRange)
    );
    assert!(huge.to_json_number(&forty_nines, false).is_ok());

    // Non-finite floats are rejected.
    assert_eq!(ExactDecimal::from_finite_f64(f64::NAN), None);
    assert_eq!(ExactDecimal::from_finite_f64(f64::INFINITY), None);
    assert_eq!(ExactDecimal::from_finite_f64(f64::NEG_INFINITY), None);
}
