//! Materials that are drawn by a shader file, see [`ShaderMaterial`].

mod compile;
#[cfg(test)]
mod tests;

pub use compile::ShaderMaterialError;

use alloc::sync::Arc;
use core::time::Duration;

use bevy_app::{App, Plugin, PostUpdate};
use bevy_asset::{
    Asset, AssetEvent, AssetEventSystems, AssetId, AssetLoadFailedEvent, AssetServer, Assets,
    Handle, LoadState, UntypedAssetId, VisitAssetDependencies,
};
use bevy_color::{Color, ColorToComponents};
use bevy_ecs::{
    prelude::*,
    system::{lifetimeless::SRes, SystemParamItem},
};
use bevy_image::Image;
use bevy_log::{error, warn};
use bevy_material::{AlphaMode, OpaqueRendererMethod};
use bevy_math::{Vec2, Vec3, Vec4};
use bevy_mesh::MeshVertexBufferLayoutRef;
use bevy_platform::{
    collections::{HashMap, HashSet},
    time::Instant,
};
use bevy_reflect::{std_traits::ReflectDefault, Reflect};
use bevy_render::{
    render_asset::RenderAssets,
    render_resource::{
        AsBindGroup, AsBindGroupError, BindGroupBuilder, BindGroupLayout, BindGroupLayoutEntry,
        BindingType, BufferBindingType, BufferInitDescriptor, BufferUsages,
        RenderPipelineDescriptor, SamplerBindingType, ShaderStages, SpecializedMeshPipelineError,
        TextureSampleType, TextureViewDimension, UnpreparedBindingResource,
    },
    renderer::RenderDevice,
    texture::{FallbackImage, GpuImage},
};
use bevy_shader::{Shader, ShaderRef};

use self::compile::{compile, Problem, SETTINGS_BINDING, TEXTURES};
use crate::{
    Material, MaterialPipeline, MaterialPipelineKey, MaterialPlugin, StandardMaterial,
    StandardMaterialKey,
};

/// A [`StandardMaterial`] whose surface is worked out by a `.wesl` file, with values for the settings that the file
/// declares.
///
/// The file has a function `surface`, which changes the input of the lighting, and can have a function `displace`, which
/// moves the vertices in the world. Both are optional. A file with a fragment shader of its own is used as it is, and only
/// in the main pass.
///
/// The settings are the fields of a struct at binding 100, which can be `f32`, `i32`, `u32` and vectors of `f32`. Textures
/// are at the bindings 101, 103, 105 and 107, each with its sampler at the next one, but not on WebGL 2. A constant `DEFAULTS` of the type of the
/// struct has the values for settings that the material does not set.
///
/// ```wgsl
/// import bevy_pbr::render::pbr_types::PbrInput;
///
/// struct Stripes {
///     color: vec4<f32>,
///     count: f32,
/// }
/// const DEFAULTS = Stripes(vec4(0.8, 0.1, 0.1, 1.0), 8.0);
///
/// @group(constants::MATERIAL_BIND_GROUP) @binding(100) var<uniform> stripes: Stripes;
///
/// fn surface(input: PbrInput, uv: vec2<f32>, time: f32) -> PbrInput {
///     var out = input;
///     if fract(uv.x * stripes.count) < 0.5 {
///         out.material.base_color = stripes.color;
///     }
///     return out;
/// }
///
/// fn displace(world_position: vec3<f32>, uv: vec2<f32>, time: f32) -> vec3<f32> {
///     return world_position + vec3(0.0, 0.1 * sin(time), 0.0);
/// }
/// ```
///
/// When the file changes while it is watched, the material goes on with the last version that compiles.
/// [`ShaderMaterialShaders`] has the settings of each file, and what is wrong with it.
///
/// A `.bmat` file is a [`StandardMaterial`] unless the `.meta` file beside it names the loader of this type:
///
/// ```ron
/// (
///     meta_format_version: "1.0",
///     asset: Load(
///         loader: "bevy_scene::bsn_asset_loader::BsnAssetLoader<bevy_pbr::shader_material::ShaderMaterial>",
///         settings: (),
///     ),
/// )
/// ```
#[derive(Asset, Reflect, Clone, Default)]
#[reflect(Default, Clone)]
pub struct ShaderMaterial {
    /// The `.wesl` file.
    #[dependency]
    pub shader: Handle<Shader>,
    /// The values for the settings of the shader, by name. One that the shader does not have is left out.
    #[dependency]
    pub settings: Vec<ShaderSetting>,
    /// The material that the shader starts from.
    #[dependency]
    pub base: StandardMaterial,
    #[reflect(ignore)]
    layout: Option<Arc<ShaderMaterialLayout>>,
}

impl ShaderMaterial {
    /// A material that is drawn by `shader`, with its defaults.
    pub fn new(shader: Handle<Shader>) -> Self {
        Self {
            shader,
            ..Default::default()
        }
    }

    /// Sets the setting `name` to `value`.
    pub fn with(mut self, name: impl Into<String>, value: impl Into<ShaderValue>) -> Self {
        self.set(name, value);
        self
    }

    /// Sets the setting `name` to `value`.
    pub fn set(&mut self, name: impl Into<String>, value: impl Into<ShaderValue>) {
        let (name, value) = (name.into(), value.into());
        match self.settings.iter_mut().find(|known| known.name == name) {
            Some(known) => known.value = value,
            None => self.settings.push(ShaderSetting {
                name,
                value,
                limits: None,
            }),
        }
    }

    /// The value that the setting `name` was given.
    pub fn get(&self, name: &str) -> Option<&ShaderValue> {
        let setting = self.settings.iter().find(|setting| setting.name == name)?;
        Some(&setting.value)
    }
}

/// The value of a setting in a [`ShaderMaterial`].
#[derive(Reflect, Clone, Debug, Default, PartialEq)]
#[reflect(Default, Clone, Debug, PartialEq)]
pub struct ShaderSetting {
    /// The name of the field in the struct of the shader, or of the texture.
    pub name: String,
    /// The value.
    pub value: ShaderValue,
    /// The lowest and the highest number that the setting is meant to have. Other numbers are possible.
    pub limits: Option<Vec2>,
}

impl VisitAssetDependencies for ShaderSetting {
    fn visit_dependencies(&self, visit: &mut impl FnMut(UntypedAssetId)) {
        if let ShaderValue::Texture(Some(image)) = &self.value {
            visit(image.id().untyped());
        }
    }
}

/// A value of a [`ShaderSetting`].
#[derive(Reflect, Clone, Debug, PartialEq)]
#[reflect(Default, Clone, Debug, PartialEq)]
pub enum ShaderValue {
    /// A `f32`.
    Float(f32),
    /// An `i32`.
    Int(i32),
    /// A `u32`.
    UInt(u32),
    /// An `i32` or a `u32` that is 0 or 1.
    Toggle(bool),
    /// A `vec2<f32>`.
    Vec2(Vec2),
    /// A `vec3<f32>`.
    Vec3(Vec3),
    /// A `vec4<f32>`.
    Vec4(Vec4),
    /// A `vec4<f32>`, or a `vec3<f32>` without the alpha, with the color in linear RGB.
    Color(Color),
    /// A `texture_2d<f32>`, which is white without an image.
    Texture(Option<Handle<Image>>),
}

impl Default for ShaderValue {
    fn default() -> Self {
        Self::Float(0.0)
    }
}

macro_rules! impl_from {
    ($($ty:ty => $variant:ident),*) => {
        $(impl From<$ty> for ShaderValue {
            fn from(value: $ty) -> Self {
                Self::$variant(value.into())
            }
        })*
    };
}
impl_from!(
    f32 => Float, i32 => Int, u32 => UInt, bool => Toggle, Vec2 => Vec2, Vec3 => Vec3, Vec4 => Vec4,
    Color => Color, Handle<Image> => Texture
);

/// The type of a setting in the file of a shader.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShaderSettingType {
    /// A `f32`.
    Float,
    /// An `i32`.
    Int,
    /// A `u32`.
    UInt,
    /// A `vec2<f32>`.
    Vec2,
    /// A `vec3<f32>`.
    Vec3,
    /// A `vec4<f32>`.
    Vec4,
    /// A `texture_2d<f32>` with a sampler.
    Texture,
}

impl ShaderSettingType {
    /// Whether a setting of this type can have `value`.
    pub fn fits(self, value: &ShaderValue) -> bool {
        matches!(
            (self, value),
            (Self::Float, ShaderValue::Float(_))
                | (Self::Int, ShaderValue::Int(_) | ShaderValue::Toggle(_))
                | (Self::UInt, ShaderValue::UInt(_) | ShaderValue::Toggle(_))
                | (Self::Vec2, ShaderValue::Vec2(_))
                | (Self::Vec3, ShaderValue::Vec3(_) | ShaderValue::Color(_))
                | (Self::Vec4, ShaderValue::Vec4(_) | ShaderValue::Color(_))
                | (Self::Texture, ShaderValue::Texture(_))
        )
    }

    /// The plain value with `numbers`. Those that are missing are 0.
    fn value_of(self, numbers: &[f64]) -> ShaderValue {
        let number = |index: usize| numbers.get(index).copied().unwrap_or_default();
        let float = |index: usize| number(index) as f32;
        match self {
            Self::Float => ShaderValue::Float(float(0)),
            Self::Int => ShaderValue::Int(number(0) as i32),
            Self::UInt => ShaderValue::UInt(number(0) as u32),
            Self::Vec2 => ShaderValue::Vec2(Vec2::new(float(0), float(1))),
            Self::Vec3 => ShaderValue::Vec3(Vec3::new(float(0), float(1), float(2))),
            Self::Vec4 => ShaderValue::Vec4(Vec4::new(float(0), float(1), float(2), float(3))),
            Self::Texture => ShaderValue::Texture(None),
        }
    }
}

/// A setting that the file of a shader declares.
#[derive(Clone, Debug, PartialEq)]
pub struct ShaderSettingInfo {
    /// The name in the file.
    pub name: String,
    /// The type in the file.
    pub ty: ShaderSettingType,
    /// The value that is used if the material has none.
    pub default: ShaderValue,
    /// Where the field is in the struct in bytes, or the binding of the texture.
    place: u32,
}

/// How a [`ShaderMaterial`] is drawn, for the materials with the same shader.
#[derive(Debug, Default)]
pub struct ShaderMaterialLayout {
    settings: Vec<ShaderSettingInfo>,
    size: u32,
    fragment: Option<Handle<Shader>>,
    vertex: Option<Handle<Shader>>,
    has_own_fragment: bool,
}

impl ShaderMaterialLayout {
    /// The settings in the order of the file, with the textures last.
    pub fn settings(&self) -> &[ShaderSettingInfo] {
        &self.settings
    }

    fn value<'a>(
        &'a self,
        info: &'a ShaderSettingInfo,
        set: &'a [ShaderSetting],
    ) -> &'a ShaderValue {
        let set = set.iter().find(|set| set.name == info.name);
        let set = set.map(|set| &set.value);
        set.filter(|value| info.ty.fits(value))
            .unwrap_or(&info.default)
    }

    /// The struct with the settings as it is in a uniform buffer.
    fn bytes(&self, set: &[ShaderSetting]) -> Vec<u8> {
        let mut bytes = vec![0; self.size.next_multiple_of(16).max(16) as usize];
        let mut write = |place: u32, words: &[[u8; 4]]| {
            for (word, start) in words.iter().zip((place as usize..).step_by(4)) {
                bytes[start..start + 4].copy_from_slice(word);
            }
        };
        for info in &self.settings {
            let floats = |floats: &[f32]| floats.iter().map(|it| it.to_le_bytes()).collect();
            let words: Vec<[u8; 4]> = match self.value(info, set) {
                ShaderValue::Float(value) => floats(&[*value]),
                ShaderValue::Int(value) => [value.to_le_bytes()].into(),
                ShaderValue::UInt(value) => [value.to_le_bytes()].into(),
                ShaderValue::Toggle(value) => [u32::from(*value).to_le_bytes()].into(),
                ShaderValue::Vec2(value) => floats(&value.to_array()),
                ShaderValue::Vec3(value) => floats(&value.to_array()),
                ShaderValue::Vec4(value) => floats(&value.to_array()),
                ShaderValue::Color(color) => {
                    let color = color.to_linear().to_f32_array();
                    floats(
                        &color[..if info.ty == ShaderSettingType::Vec3 {
                            3
                        } else {
                            4
                        }],
                    )
                }
                ShaderValue::Texture(_) => continue,
            };
            write(info.place, &words);
        }
        bytes
    }

    /// What of `settings` the shader does not have.
    fn unknown(&self, settings: &[ShaderSetting]) -> Vec<String> {
        let unknown = settings.iter().filter(|set| {
            let mut known = self.settings.iter();
            !known.any(|info| info.name == set.name && info.ty.fits(&set.value))
        });
        unknown.map(|set| set.name.clone()).collect()
    }
}

/// The shaders that [`ShaderMaterial`]s use.
#[derive(Resource, Default)]
pub struct ShaderMaterialShaders {
    shaders: HashMap<AssetId<Shader>, UsedShader>,
    /// For materials without a shader, or with one that never compiled.
    plain: Arc<ShaderMaterialLayout>,
    version: u32,
}

#[derive(Default)]
struct UsedShader {
    layout: Option<Arc<ShaderMaterialLayout>>,
    error: Option<ShaderMaterialError>,
    is_outdated: bool,
    /// Since when an import is missing.
    missing_since: Option<Instant>,
}

impl UsedShader {
    /// Whether the file changed and may still be loading.
    fn is_new(&self) -> bool {
        self.is_outdated && self.missing_since.is_none()
    }

    fn fail(&mut self, path: &str, error: ShaderMaterialError) {
        if self.error.as_ref() != Some(&error) {
            error!("The shader `{path}` cannot be used for a material: {error}");
        }
        self.error = Some(error);
    }
}

impl ShaderMaterialShaders {
    /// The last version of `shader` that compiled.
    pub fn layout(&self, shader: impl Into<AssetId<Shader>>) -> Option<&ShaderMaterialLayout> {
        self.shaders.get(&shader.into())?.layout.as_deref()
    }

    /// What is wrong with the file of `shader` as it is now.
    pub fn error(&self, shader: impl Into<AssetId<Shader>>) -> Option<&ShaderMaterialError> {
        self.shaders.get(&shader.into())?.error.as_ref()
    }

    /// Compiles `shader` as it is in `shaders`. If that fails, its last version stays. With `check`, what is wrong in its
    /// functions is found here and not only when it is drawn.
    pub fn compile(&mut self, shader: AssetId<Shader>, shaders: &mut Assets<Shader>, check: bool) {
        let Some(source) = shaders.get(shader) else {
            return;
        };
        self.version += 1;
        let path = source.path.clone();
        let compiled = compile(source, shaders.iter(), self.version, check);
        let used = self.shaders.entry(shader).or_default();
        used.is_outdated = matches!(compiled, Err(Problem::Import));
        if !used.is_outdated {
            used.missing_since = None;
        }
        match compiled {
            Ok(compiled) => {
                let imported = compiled.imported.into_iter().map(|file| shaders.add(file));
                let imported = imported.collect::<Vec<_>>();
                let user = compiled.user.map(|mut user| {
                    user.file_dependencies.extend(imported);
                    shaders.add(user)
                });
                let mut add = |shader: Option<Shader>| {
                    shader.map(|mut shader| {
                        shader.file_dependencies.extend(user.clone());
                        shaders.add(shader)
                    })
                };
                let fragment = add(compiled.fragment);
                let vertex = add(compiled.vertex);
                used.layout = Some(Arc::new(ShaderMaterialLayout {
                    settings: compiled.settings,
                    size: compiled.size,
                    fragment: match compiled.has_own_fragment {
                        true => user,
                        false => fragment,
                    },
                    vertex,
                    has_own_fragment: compiled.has_own_fragment,
                }));
                used.error = None;
            }
            Err(Problem::Import) => {
                if used.missing_since.is_none() {
                    used.missing_since = Some(Instant::now());
                    let missing = ShaderMaterialError::from(Problem::Import);
                    used.error.take_if(|error| *error != missing);
                }
            }
            Err(Problem::Error(error)) => used.fail(&path, error),
        }
    }

    /// The shaders whose files cannot be used as they are now.
    pub fn errors(&self) -> impl Iterator<Item = (AssetId<Shader>, &ShaderMaterialError)> {
        let errors = self.shaders.iter();
        errors.filter_map(|(id, shader)| Some((*id, shader.error.as_ref()?)))
    }
}

/// The settings that the file of `shader` declares, in the order of the file with the textures last. What it imports has to
/// be in `library`.
pub fn shader_settings(
    shader: &Shader,
    library: &Assets<Shader>,
) -> Result<Vec<ShaderSettingInfo>, ShaderMaterialError> {
    Ok(compile(shader, library.iter(), 0, false)?.settings)
}

/// How long an import can be missing before that is an error.
const LONGEST_WAIT: Duration = Duration::from_secs(2);

/// Adds [`ShaderMaterial`].
#[derive(Default)]
pub(crate) struct ShaderMaterialPlugin {
    pub(crate) debug_flags: bevy_render::RenderDebugFlags,
}

impl Plugin for ShaderMaterialPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(MaterialPlugin::<ShaderMaterial> {
            debug_flags: self.debug_flags,
            ..Default::default()
        })
        .register_type::<Handle<Shader>>()
        .init_resource::<ShaderMaterialShaders>()
        .add_systems(PostUpdate, update_shaders.before(AssetEventSystems));
    }
}

/// Compiles the shaders of materials that are new or have changed, and gives them to the materials.
fn update_shaders(
    mut used: ResMut<ShaderMaterialShaders>,
    mut materials: ResMut<Assets<ShaderMaterial>>,
    mut shaders: ResMut<Assets<Shader>>,
    mut changed_materials: MessageReader<AssetEvent<ShaderMaterial>>,
    mut changed_shaders: MessageReader<AssetEvent<Shader>>,
    mut failed_shaders: MessageReader<AssetLoadFailedEvent<Shader>>,
    asset_server: Res<AssetServer>,
) {
    let mut open = HashSet::<AssetId<ShaderMaterial>>::default();
    for event in changed_materials.read() {
        if let AssetEvent::Added { id } | AssetEvent::Modified { id } = event {
            open.insert(*id);
        }
    }
    let changed = changed_shaders.read().filter_map(|event| match event {
        AssetEvent::Added { id } | AssetEvent::Modified { id } => Some(*id),
        _ => None,
    });
    let changed = changed.collect::<HashSet<_>>();
    let has_failed = failed_shaders.read().count() > 0;
    let is_watching = asset_server.watching_for_changes();
    let is_missing = |shader: &UsedShader| {
        let since = shader.missing_since;
        let since = since.filter(|_| shader.error.is_none() || is_watching);
        since.is_some_and(|since| since.elapsed() > LONGEST_WAIT)
    };
    let is_waiting = |shader: &UsedShader| shader.is_new() || is_missing(shader);
    let has_changes = !changed.is_empty() || !open.is_empty() || has_failed;
    if !has_changes && !used.shaders.values().any(is_waiting) {
        return;
    }

    for id in &open {
        if let Some(material) = materials.get(*id) {
            let shader = material.shader.id();
            if shader != AssetId::default() {
                let new = || UsedShader {
                    is_outdated: true,
                    ..Default::default()
                };
                used.shaders.entry(shader).or_insert_with(new);
            }
        }
    }
    let used = &mut *used;
    for (id, shader) in &mut used.shaders {
        if uses_any(&shaders, *id, &changed) {
            shader.is_outdated = true;
            shader.missing_since = None;
        }
    }

    for (id, shader) in &mut used.shaders {
        if is_missing(shader)
            && let Some(source) = shaders.get(*id)
        {
            shader.fail(&source.path, Problem::Import.into());
            if is_watching {
                // The file may exist by now, and only loading the files that import it again finds it.
                shader.missing_since = Some(Instant::now());
                for file in files_of(&shaders, *id) {
                    if let Some(path) = asset_server.get_path(file) {
                        asset_server.reload(path);
                    }
                }
            }
        }
    }
    for (id, shader) in &mut used.shaders {
        let state = (shader.is_outdated || has_failed).then(|| asset_server.load_state(*id));
        if let Some(LoadState::Failed(error)) = state {
            let path = asset_server.get_path(*id);
            let path = path.map(|path| path.to_string()).unwrap_or_default();
            shader.is_outdated = false;
            shader.fail(&path, format!("The file cannot be loaded: {error}").into());
        }
    }

    let is_loaded = |id: AssetId<Shader>| {
        let mut files = files_of(&shaders, id).into_iter();
        shaders.contains(id) && !files.any(|file| asset_server.load_state(file).is_loading())
    };
    let is_due =
        |shader: &UsedShader| shader.is_new() || (shader.is_outdated && !changed.is_empty());
    let outdated = used.shaders.iter();
    let outdated = outdated.filter(|(id, it)| is_due(it) && is_loaded(**id));
    let outdated = outdated.map(|(id, _)| *id).collect::<Vec<_>>();
    for id in outdated {
        used.compile(id, &mut shaders, asset_server.watching_for_changes());
    }

    let given = materials.iter().filter_map(|(id, material)| {
        let layout = match used.shaders.get(&material.shader.id()) {
            Some(shader) => match (&shader.layout, &shader.error) {
                (Some(layout), _) => layout,
                (None, Some(_)) => &used.plain,
                (None, None) => return None,
            },
            None => &used.plain,
        };
        let known = material.layout.as_ref();
        let is_known = known.is_some_and(|known| Arc::ptr_eq(known, layout));
        (!is_known).then(|| (id, layout.clone()))
    });
    for (id, layout) in given.collect::<Vec<_>>() {
        let path = asset_server.get_path(id);
        if let Some(mut material) = materials.get_mut(id) {
            if !layout.settings.is_empty() {
                for name in layout.unknown(&material.settings) {
                    let path = path.as_ref().map(ToString::to_string).unwrap_or_default();
                    warn!("The shader of the material `{path}` has no setting `{name}` of that type, so it is not used");
                }
            }
            material.layout = Some(layout);
        }
    }
}

/// Whether `shader` or a file it imports is in `changed`.
fn uses_any(
    shaders: &Assets<Shader>,
    shader: AssetId<Shader>,
    changed: &HashSet<AssetId<Shader>>,
) -> bool {
    !changed.is_empty() && !files_of(shaders, shader).is_disjoint(changed)
}

/// The shader and all files that it imports. Files can import each other.
fn files_of(shaders: &Assets<Shader>, shader: AssetId<Shader>) -> HashSet<AssetId<Shader>> {
    let mut files = HashSet::new();
    let mut open = vec![shader];
    while let Some(id) = open.pop() {
        if files.insert(id)
            && let Some(shader) = shaders.get(id)
        {
            open.extend(shader.file_dependencies.iter().map(Handle::id));
        }
    }
    files
}

/// What the pipeline of a [`ShaderMaterial`] depends on.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct ShaderMaterialKey {
    base: StandardMaterialKey,
    fragment: Option<Handle<Shader>>,
    vertex: Option<Handle<Shader>>,
    has_own_fragment: bool,
}

impl AsBindGroup for ShaderMaterial {
    type Data = ShaderMaterialKey;
    type Param = (
        <StandardMaterial as AsBindGroup>::Param,
        SRes<RenderAssets<GpuImage>>,
        SRes<FallbackImage>,
    );

    fn label() -> &'static str {
        "shader_material"
    }

    fn bind_group_data(&self) -> Self::Data {
        let layout = self.layout.as_deref();
        ShaderMaterialKey {
            base: self.base.bind_group_data(),
            fragment: layout.and_then(|layout| layout.fragment.clone()),
            vertex: layout.and_then(|layout| layout.vertex.clone()),
            has_own_fragment: layout.is_some_and(|layout| layout.has_own_fragment),
        }
    }

    fn build_bind_group(
        &self,
        layout: &BindGroupLayout,
        render_device: &RenderDevice,
        (base, images, fallback): &mut SystemParamItem<'_, '_, Self::Param>,
        _: bool,
        output: &mut BindGroupBuilder,
    ) -> Result<(), AsBindGroupError> {
        let Some(shader) = &self.layout else {
            return Err(AsBindGroupError::RetryNextUpdate);
        };
        self.base
            .build_bind_group(layout, render_device, base, true, output)?;

        let buffer = render_device.create_buffer_with_data(&BufferInitDescriptor {
            label: Some("shader_material_settings"),
            contents: &shader.bytes(&self.settings),
            usage: BufferUsages::UNIFORM,
        });
        let resources = &mut output.binding_resources;
        resources.push((SETTINGS_BINDING, UnpreparedBindingResource::Buffer(buffer)));
        for binding in texture_bindings() {
            let info = shader
                .settings
                .iter()
                .find(|info| info.ty == ShaderSettingType::Texture && info.place == binding);
            let image = match info.map(|info| shader.value(info, &self.settings)) {
                Some(ShaderValue::Texture(Some(image))) => {
                    images.get(image).ok_or(AsBindGroupError::RetryNextUpdate)?
                }
                _ => &fallback.d2,
            };
            resources.push((
                binding,
                UnpreparedBindingResource::TextureView(
                    TextureViewDimension::D2,
                    image.texture_view.clone(),
                ),
            ));
            resources.push((
                binding + 1,
                UnpreparedBindingResource::Sampler(
                    SamplerBindingType::Filtering,
                    image.sampler.clone(),
                ),
            ));
        }
        Ok(())
    }

    fn bind_group_layout_entries(
        render_device: &RenderDevice,
        _: bool,
    ) -> Vec<BindGroupLayoutEntry> {
        let mut entries = StandardMaterial::bind_group_layout_entries(render_device, true);
        let entry = |binding, ty| BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::VERTEX_FRAGMENT,
            ty,
            count: None,
        };
        entries.push(entry(
            SETTINGS_BINDING,
            BindingType::Buffer {
                ty: BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
        ));
        for binding in texture_bindings() {
            entries.push(entry(
                binding,
                BindingType::Texture {
                    sample_type: TextureSampleType::Float { filterable: true },
                    view_dimension: TextureViewDimension::D2,
                    multisampled: false,
                },
            ));
            entries.push(entry(
                binding + 1,
                BindingType::Sampler(SamplerBindingType::Filtering),
            ));
        }
        entries
    }
}

fn texture_bindings() -> impl Iterator<Item = u32> {
    (0..TEXTURES).map(|index| SETTINGS_BINDING + 1 + 2 * index)
}

impl Material for ShaderMaterial {
    fn fragment_shader() -> ShaderRef {
        StandardMaterial::fragment_shader()
    }

    fn prepass_fragment_shader() -> ShaderRef {
        StandardMaterial::prepass_fragment_shader()
    }

    fn deferred_fragment_shader() -> ShaderRef {
        StandardMaterial::deferred_fragment_shader()
    }

    fn alpha_mode(&self) -> AlphaMode {
        self.base.alpha_mode()
    }

    fn opaque_render_method(&self) -> OpaqueRendererMethod {
        match &self.layout {
            Some(layout) if layout.has_own_fragment => OpaqueRendererMethod::Forward,
            _ => self.base.opaque_render_method(),
        }
    }

    fn depth_bias(&self) -> f32 {
        self.base.depth_bias()
    }

    fn reads_view_transmission_texture(&self) -> bool {
        self.base.reads_view_transmission_texture()
    }

    fn specialize(
        pipeline: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        layout: &MeshVertexBufferLayoutRef,
        key: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        let shader = key.bind_group_data;
        let base = MaterialPipelineKey {
            mesh_key: key.mesh_key,
            bind_group_data: shader.base,
        };
        StandardMaterial::specialize(pipeline, descriptor, layout, base)?;
        let is_prepass = descriptor
            .vertex
            .shader_defs
            .contains(&"PREPASS_PIPELINE".into());
        if let Some(vertex) = shader.vertex {
            descriptor.vertex.shader = vertex;
        }
        if let (Some(fragment), Some(state)) = (shader.fragment, &mut descriptor.fragment)
            && !(is_prepass && shader.has_own_fragment)
        {
            state.shader = fragment;
        }
        Ok(())
    }
}
