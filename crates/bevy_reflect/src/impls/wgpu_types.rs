use crate::{ReflectDeserialize, ReflectSerialize};
use bevy_reflect_derive::{impl_reflect, impl_reflect_opaque};
use wgpu_types::Face;

impl_reflect_opaque!(::wgpu_types::TextureFormat(
    Clone,
    Debug,
    Hash,
    PartialEq,
    Deserialize,
    Serialize,
));
impl_reflect_opaque!(::wgpu_types::BlendState(
    Clone,
    Debug,
    Hash,
    PartialEq,
    Deserialize,
    Serialize,
));
impl_reflect!(
    #[reflect(Clone, Debug, Hash, PartialEq, Deserialize, Serialize)]
    #[type_path = "wgpu_types"]
    enum Face {
        Front = 0,
        Back = 1,
    }
);
