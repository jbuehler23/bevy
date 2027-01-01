//! Whether two values are the same, apart from rounding.

use bevy::reflect::{enums::Enum, PartialReflect, ReflectRef, TypeRegistry};
use bevy_remote::schemas::reflect_json::value_to_json;

/// How far apart two floats of the same size can be, in units in the last place. It is at most about
/// one part in two million of an `f32`.
const MAX_UNITS: u64 = 4;

/// Whether two values are the same. Floats can differ by what is lost when a program computes them
/// again, for example when physics turns a transform into its own form and back.
pub fn is_same(a: &dyn PartialReflect, b: &dyn PartialReflect, registry: &TypeRegistry) -> bool {
    is_close(a, b, registry) || value_to_json(a, registry) == value_to_json(b, registry)
}

fn is_close(a: &dyn PartialReflect, b: &dyn PartialReflect, registry: &TypeRegistry) -> bool {
    if let (Some(a), Some(b)) = (a.try_downcast_ref(), b.try_downcast_ref()) {
        return is_close_f32(*a, *b);
    }
    if let (Some(a), Some(b)) = (a.try_downcast_ref(), b.try_downcast_ref()) {
        return is_close_f64(*a, *b);
    }
    if a.reflect_partial_eq(b) == Some(true) {
        return true;
    }
    let all = |a: Vec<&dyn PartialReflect>, b: Vec<&dyn PartialReflect>| {
        let mut pairs = a.iter().zip(&b);
        a.len() == b.len() && pairs.all(|(a, b)| is_same(*a, *b, registry))
    };
    match (a.reflect_ref(), b.reflect_ref()) {
        (ReflectRef::Struct(a), ReflectRef::Struct(b)) => {
            let is_same = |(name, a)| b.field(name).is_some_and(|b| is_same(a, b, registry));
            a.field_len() == b.field_len() && a.iter_fields().all(is_same)
        }
        (ReflectRef::TupleStruct(a), ReflectRef::TupleStruct(b)) => {
            all(a.iter_fields().collect(), b.iter_fields().collect())
        }
        (ReflectRef::Tuple(a), ReflectRef::Tuple(b)) => {
            all(a.iter_fields().collect(), b.iter_fields().collect())
        }
        (ReflectRef::List(a), ReflectRef::List(b)) => all(a.iter().collect(), b.iter().collect()),
        (ReflectRef::Array(a), ReflectRef::Array(b)) => all(a.iter().collect(), b.iter().collect()),
        (ReflectRef::Enum(a), ReflectRef::Enum(b)) => {
            a.variant_name() == b.variant_name() && all(held_by(a), held_by(b))
        }
        _ => false,
    }
}

fn held_by(value: &dyn Enum) -> Vec<&dyn PartialReflect> {
    value.iter_fields().map(|field| field.value()).collect()
}

/// Small values are compared by their distance, as their last places are lost when they are computed
/// together with larger ones such as the other numbers of a rotation.
fn is_close_f32(a: f32, b: f32) -> bool {
    let is_finite = a.is_finite() && b.is_finite();
    let is_near = || (a - b).abs() <= f32::EPSILON;
    let units = || u64::from(a.to_bits().abs_diff(b.to_bits()));
    a == b || is_finite && (is_near() || a.signum() == b.signum() && units() <= MAX_UNITS)
}

fn is_close_f64(a: f64, b: f64) -> bool {
    let is_finite = a.is_finite() && b.is_finite();
    let is_near = || (a - b).abs() <= f64::EPSILON;
    let units = || a.to_bits().abs_diff(b.to_bits());
    a == b || is_finite && (is_near() || a.signum() == b.signum() && units() <= MAX_UNITS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::{prelude::*, reflect::structs::Struct};

    fn same(a: &dyn PartialReflect, b: &dyn PartialReflect) -> bool {
        let is_same = is_same(a, b, &TypeRegistry::new());
        assert_eq!(is_same, super::is_same(b, a, &TypeRegistry::new()));
        is_same
    }

    #[test]
    fn rounding_is_not_a_change() {
        for (a, b) in [
            (1.9_f32, 1.9000001_f32),
            (0.052335955, 0.052335948),
            (-1.38, -1.3800001),
            (0.0, -0.0),
            (0.0, 4.4e-8),
            (-3e-8, 3e-8),
            (4000.0, 4000.0005),
        ] {
            assert!(same(&a, &b), "{a} and {b}");
        }
        assert!(same(&0.1_f64, &(0.1_f64 + 2e-17)));
        assert!(same(&(0.1_f64 + 0.2), &0.3_f64));
        assert!(same(
            &Some(vec![(1.9_f32, 2_u8)]),
            &Some(vec![(1.9000001_f32, 2_u8)])
        ));
    }

    #[test]
    fn a_small_change_counts() {
        for (a, b) in [
            (1.9_f32, 1.90001_f32),
            (0.0, 0.000001),
            (0.05, 0.050001),
            (1000.0, 1000.001),
            (1.0, -1.0),
            (f32::MAX, f32::INFINITY),
        ] {
            assert!(!same(&a, &b), "{a} and {b}");
        }
        assert!(!same(&1.9_f64, &f64::from(1.9_f32)));
        assert!(!same(&1_u32, &2_u32));
        assert!(!same(&Some(1.0_f32), &None::<f32>));
        assert!(!same(&vec![1.0_f32], &vec![1.0_f32, 1.0]));
    }

    #[test]
    fn a_transform_is_compared_by_its_numbers() {
        let placed = Transform::from_xyz(1.9, 0.0, -1.38).with_rotation(Quat::from_xyzw(
            0.0,
            0.052335955,
            0.0,
            0.99862957,
        ));
        let mut computed = placed;
        computed.translation = Vec3::new(1.9000001, 1e-8, -1.3800001);
        computed.rotation = Quat::from_xyzw(0.0, 0.052335948, 2e-9, 0.9986296);
        assert!(same(&placed, &computed));
        assert!(same(&placed, &computed.to_dynamic_struct().unwrap()));
        computed.rotation = Quat::from_xyzw(0.0, 0.05234, 0.0, 0.9986293);
        assert!(!same(&placed, &computed));
    }
}
