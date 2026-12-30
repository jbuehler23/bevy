//! Rotations as angles in degrees around the X, Y and Z axes.

use bevy_math::{DQuat, DVec3, DVec4, EulerRot};
use bevy_reflect::{PartialReflect, ReflectMut, ReflectRef};

use super::{edit::FieldWrite, types::FieldType};

/// The type paths of the quaternions that are shown as angles.
const QUATERNIONS: [&str; 2] = ["glam::Quat", "glam::DQuat"];

const PARTS: [&str; 4] = ["x", "y", "z", "w"];

/// The largest angle in radians between rotations that count as the same, which is above the
/// rounding errors of an `f32` quaternion and below what a shown angle can express.
const SAME_ROTATION: f64 = 5e-7;

/// The cosine of the angle around X below which the angles around Y and Z turn around the same axis.
const ALIGNED: f64 = 1e-6;

/// The angles of the rotation `value` of the type `ty`, or `None` if it is something else. A quaternion
/// that is no rotation, such as one of zeros, has no angles and counts as unrotated.
pub(super) fn angles_of(value: &dyn PartialReflect, ty: FieldType<'_>) -> Option<DVec3> {
    quaternion(value, ty).map(|parts| angles(normalize(parts)))
}

/// The value shown for `angle`, without the rounding errors of the quaternion it is read from.
pub(super) fn shown_angle(angle: f64) -> f64 {
    (angle * 1e4).round() / 1e4 + 0.0
}

/// Whether two sets of angles describe the same rotation.
pub(super) fn same_angles(left: DVec3, right: DVec3) -> bool {
    left == right || same_rotation(rotation(left), rotation(right))
}

/// Writes the rotation with `angles` into the quaternion `field` of the type `ty`.
pub(super) fn write_angles(
    field: &mut dyn PartialReflect,
    angles: DVec3,
    ty: FieldType<'_>,
) -> FieldWrite {
    let Some(current) = quaternion(field, ty).filter(|_| angles.is_finite()) else {
        return FieldWrite::Rejected;
    };
    let rotation = rotation(angles);
    let current = current.try_normalize().map(DQuat::from_vec4);
    if current.is_some_and(|current| same_rotation(current, rotation)) {
        return FieldWrite::Unchanged;
    }
    let ReflectMut::Struct(field) = field.reflect_mut() else {
        return FieldWrite::Rejected;
    };
    for (name, value) in PARTS.into_iter().zip(rotation.to_array()) {
        let Some(part) = field.field_mut(name) else {
            continue;
        };
        if let Some(part) = part.try_downcast_mut::<f32>() {
            *part = value as f32;
        } else if let Some(part) = part.try_downcast_mut::<f64>() {
            *part = value;
        }
    }
    FieldWrite::Written
}

fn quaternion(value: &dyn PartialReflect, ty: FieldType<'_>) -> Option<DVec4> {
    if !QUATERNIONS.contains(&ty.type_path(value)?) {
        return None;
    }
    let ReflectRef::Struct(value) = value.reflect_ref() else {
        return None;
    };
    let mut parts = [0.0; 4];
    for (part, name) in parts.iter_mut().zip(PARTS) {
        let field = value.field(name)?;
        *part = match field.try_downcast_ref::<f32>() {
            Some(value) => f64::from(*value),
            None => *field.try_downcast_ref::<f64>()?,
        };
    }
    Some(DVec4::from_array(parts))
}

fn normalize(parts: DVec4) -> DQuat {
    parts
        .try_normalize()
        .map_or(DQuat::IDENTITY, DQuat::from_vec4)
}

fn same_rotation(left: DQuat, right: DQuat) -> bool {
    let (left, right) = (DVec4::from(left), DVec4::from(right));
    2.0 * (left - right).length().min((left + right).length()) < SAME_ROTATION
}

/// The quaternion with a positive `w` that rotates by `angles`.
fn rotation(angles: DVec3) -> DQuat {
    let [x, y, z] = angles.to_array().map(|angle| (angle % 360.0).to_radians());
    let parts = DVec4::from(DQuat::from_euler(EulerRot::YXZ, y, x, z));
    let parts = if parts.w < 0.0 { -parts } else { parts };
    let without_noise = |part: f64| if part.abs() < 1e-12 { 0.0 } else { part };
    DQuat::from_array(parts.to_array().map(without_noise))
}

/// The angles of a normalized quaternion in the order [`EulerRot::YXZ`]. When the axes of Y and Z are
/// aligned, the angle around Z is zero.
fn angles(rotation: DQuat) -> DVec3 {
    let right = rotation * DVec3::X;
    let up = rotation * DVec3::Y;
    let forward = rotation * DVec3::Z;
    let cos_x = right.y.hypot(up.y);
    let x = (-forward.y).atan2(cos_x);
    let (y, z) = if cos_x < ALIGNED {
        ((-right.z).atan2(right.x), 0.0)
    } else {
        (forward.x.atan2(forward.z), right.y.atan2(up.y))
    };
    let degrees = |angle: f64| match angle.to_degrees() {
        half if half < -179.99999 => half + 360.0,
        angle => angle + 0.0,
    };
    DVec3::new(degrees(x), degrees(y), degrees(z))
}
