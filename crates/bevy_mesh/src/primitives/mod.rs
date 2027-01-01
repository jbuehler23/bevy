//! Mesh generation for [primitive shapes](bevy_shape).
//!
//! Primitives that support meshing implement the [`Meshable`] trait.
//! Calling [`mesh`](Meshable::mesh) will return either a [`Mesh`] or a builder
//! that can be used to specify shape-specific configuration for creating the [`Mesh`].
//!
//! ```
//! # use bevy_asset::Assets;
//! # use bevy_ecs::prelude::ResMut;
//! # use bevy_shape::Circle;
//! # use bevy_mesh::*;
//! #
//! # fn setup(mut meshes: ResMut<Assets<Mesh>>) {
//! // Create circle mesh with default configuration
//! let circle = meshes.add(Circle { radius: 25.0 });
//!
//! // Specify number of vertices
//! let circle = meshes.add(Circle { radius: 25.0 }.mesh().resolution(64));
//! # }
//! ```

mod dim2;
pub use dim2::*;

mod dim3;
pub use dim3::*;

mod extrusion;
pub use extrusion::*;

use super::Mesh;
use bevy_reflect::{GetTypeRegistration, Reflect, TypePath, TypeRegistry};
use bevy_shape::*;

/// A trait for shapes that can be turned into a [`Mesh`].
pub trait Meshable {
    /// The output of [`Self::mesh`]. This will be a [`MeshBuilder`] used for creating a [`Mesh`].
    type Output: MeshBuilder;

    /// Creates a [`Mesh`] for a shape.
    fn mesh(&self) -> Self::Output;
}

/// A trait used to build [`Mesh`]es from a configuration
pub trait MeshBuilder {
    /// Builds a [`Mesh`] based on the configuration in `self`.
    fn build(&self) -> Mesh;
}

impl<T: MeshBuilder> From<T> for Mesh {
    fn from(builder: T) -> Self {
        builder.build()
    }
}

/// Adds tangents, which normal maps need, to a mesh that can have them. The recursion is as deep as the number of triangles
/// that share a corner, so this is not for polygons with any number of sides.
fn with_tangents(mesh: Mesh) -> Mesh {
    #[cfg(feature = "bevy_mikktspace")]
    let mesh = {
        let mut mesh = mesh;
        let _ = mesh.generate_tangents();
        mesh
    };
    mesh
}

/// Registers the shapes and their conversions to [`Mesh`], which must be registered already.
pub(crate) fn register_shapes(registry: &mut TypeRegistry) {
    fn register<T>(
        registry: &mut TypeRegistry,
        can_be_mesh: fn(&T) -> bool,
        finish: fn(Mesh) -> Mesh,
    ) where
        T: Reflect + TypePath + GetTypeRegistration,
        Mesh: From<T>,
    {
        registry.register::<T>();
        registry.register_type_conversion(move |shape: T| match can_be_mesh(&shape) {
            true => Ok(finish(shape.into())),
            false => Err(shape),
        });
    }

    macro_rules! register_all {
        ($($shape:ty),* $(,)?) => {
            $(register::<$shape>(registry, |_| true, with_tangents);)*
        };
    }
    register_all!(
        Annulus,
        Capsule2d,
        Capsule3d,
        Circle,
        CircularSector,
        CircularSegment,
        Cone,
        ConicalFrustum,
        Cuboid,
        Cylinder,
        Ellipse,
        Plane3d,
        Rectangle,
        Rhombus,
        Segment2d,
        Segment3d,
        Sphere,
        Tetrahedron,
        Torus,
        Triangle2d,
        Triangle3d,
    );
    let plain = |mesh| mesh;
    register::<ConvexPolygon>(registry, |polygon| polygon.vertices().len() > 2, plain);
    register::<RegularPolygon>(
        registry,
        |polygon| (3..=65536).contains(&polygon.sides),
        plain,
    );
    register::<Polyline2d>(registry, |polyline| !polyline.vertices.is_empty(), plain);
    register::<Polyline3d>(registry, |polyline| !polyline.vertices.is_empty(), plain);
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy_math::Vec3;
    use bevy_reflect::convert::ReflectConvert;
    use core::any::TypeId;

    #[test]
    fn reflected_shapes_can_be_converted_to_meshes() {
        let mut registry = TypeRegistry::default();
        registry.register::<Mesh>();
        register_shapes(&mut registry);
        let convert = registry.get_type_data::<ReflectConvert>(TypeId::of::<Mesh>());
        let convert = |shape: Box<dyn Reflect>| convert.unwrap().try_convert_from(shape);

        let mesh = convert(Box::new(Cuboid::new(1.0, 2.0, 3.0))).unwrap();
        let mesh = mesh.downcast::<Mesh>().unwrap();
        assert_eq!(mesh.count_vertices(), 24);
        #[cfg(feature = "bevy_mikktspace")]
        assert!(mesh.contains_attribute(Mesh::ATTRIBUTE_TANGENT));

        assert!(convert(Box::new(Vec3::ONE)).is_err());
        assert!(convert(Box::new(Polyline3d {
            vertices: Vec::new()
        }))
        .is_err());
        for (sides, is_mesh) in [(2, false), (3, true), (65536, true), (u32::MAX, false)] {
            let polygon = RegularPolygon {
                sides,
                ..Default::default()
            };
            assert_eq!(convert(Box::new(polygon)).is_ok(), is_mesh);
        }
    }
}
