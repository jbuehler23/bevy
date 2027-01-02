use bevy_asset::AssetId;
use bevy_platform::collections::HashMap;
use bevy_shader::{
    Shader, ShaderCache, ShaderCacheError, ShaderCacheSource, ShaderDefVal, ShaderImport, Source,
};
use naga::{
    front::wgsl,
    valid::{Capabilities, ValidationFlags, Validator},
    Expression, Literal, Module, ScalarKind, TypeInner,
};
use wesl::syntax::{Attribute, GlobalDeclaration, TranslationUnit};

use super::{ShaderSettingInfo, ShaderSettingType};
use crate::MATERIAL_BIND_GROUP_INDEX;

/// The binding of the struct with the settings.
pub(super) const SETTINGS_BINDING: u32 = 100;
/// How many textures a shader can have, each with a sampler.
///
/// A material on WebGL 2 has no room for more textures than those of the standard material.
pub(super) const TEXTURES: u32 = if cfg!(all(
    feature = "webgl",
    target_arch = "wasm32",
    not(feature = "webgpu")
)) {
    0
} else {
    4
};
/// The constant with the values that settings have at the start.
const DEFAULTS: &str = "DEFAULTS";

const FRAGMENT: &str = include_str!("fragment.wesl");
const VERTEX: &str = include_str!("vertex.wesl");

/// Why a shader cannot be used for a material.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShaderMaterialError {
    /// What is wrong.
    pub message: String,
    /// The line of the file, counted from 1, if it is known.
    pub line: Option<u32>,
}

impl From<String> for ShaderMaterialError {
    fn from(message: String) -> Self {
        Self {
            message,
            line: None,
        }
    }
}

impl core::fmt::Display for ShaderMaterialError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self.line {
            Some(line) => write!(f, "line {line}: {}", self.message),
            None => f.write_str(&self.message),
        }
    }
}

/// What the file of a user declares.
#[derive(Default)]
struct Declared {
    bindings: Vec<(u32, String)>,
    has_surface: bool,
    has_displace: bool,
    has_fragment: bool,
    has_defaults: bool,
}

/// The shaders that a file is drawn with, and its settings.
#[derive(Clone, Debug, Default)]
pub(super) struct Compiled {
    pub(super) settings: Vec<ShaderSettingInfo>,
    /// The size of the struct with the settings in bytes.
    pub(super) size: u32,
    /// The copy of the file that the other shaders import.
    pub(super) user: Option<Shader>,
    /// Copies of the files that it imports.
    pub(super) imported: Vec<Shader>,
    pub(super) fragment: Option<Shader>,
    pub(super) vertex: Option<Shader>,
    /// Whether the file has a fragment shader of its own.
    pub(super) has_own_fragment: bool,
}

/// Why a shader is not compiled.
#[derive(Clone, Debug)]
pub(super) enum Problem {
    /// An import is not there, or is not loaded yet.
    Import,
    Error(ShaderMaterialError),
}

impl From<ShaderMaterialError> for Problem {
    fn from(error: ShaderMaterialError) -> Self {
        Self::Error(error)
    }
}

impl From<String> for Problem {
    fn from(message: String) -> Self {
        Self::Error(message.into())
    }
}

impl From<Problem> for ShaderMaterialError {
    fn from(problem: Problem) -> Self {
        match problem {
            Problem::Import => String::from("An import of the shader cannot be found").into(),
            Problem::Error(error) => error,
        }
    }
}

/// Reads the settings of `shader` and makes the shaders that draw it, as copies with the number `version`. With `check`
/// set, they are compiled as they are for a mesh.
pub(super) fn compile<'a>(
    shader: &Shader,
    library: impl Iterator<Item = (AssetId<Shader>, &'a Shader)>,
    version: u32,
    check: bool,
) -> Result<Compiled, Problem> {
    let Source::Wesl(source) = &shader.source else {
        return Err(String::from("Only `.wesl` files can be used for a material").into());
    };
    let declared = declared_in(source)?;
    let library = library.collect::<Vec<_>>();
    let Copies {
        user,
        module,
        imported,
    } = Copies::of(shader, &library, version)?;

    let mut compiler = Compiler::new(source, library.into_iter());
    for shader in &imported {
        compiler.add(shader.clone());
    }
    let user_id = compiler.add(user.clone());
    let (settings, size) = match declared.bindings.is_empty() {
        true => (Vec::new(), 0),
        false => settings_of(&mut compiler, &declared, &module)?,
    };

    let path = &shader.path;
    let generated = |text: &str, kind: &str| {
        let text = text.replace("user_material", &module);
        let name = format!("shader_material/{kind}_{version}.wesl");
        let mut shader = Shader::from_wesl(text, name);
        shader.path = format!("{path} ({kind})");
        shader
    };
    let fragment = declared
        .has_surface
        .then(|| generated(FRAGMENT, "fragment"));
    let vertex = declared.has_displace.then(|| generated(VERTEX, "vertex"));
    if check {
        if declared.has_fragment {
            compiler.compile(user_id, &mesh_defs())?;
        }
        for shader in [&fragment, &vertex].into_iter().flatten() {
            let id = compiler.add(shader.clone());
            compiler.compile(id, &mesh_defs())?;
            for pass in PREPASSES {
                let defs = pass.iter().map(|def| ShaderDefVal::from(*def));
                let defs = mesh_defs().into_iter().skip(1).chain(defs);
                let module = compiler.compile(id, &defs.collect::<Vec<_>>());
                let module = module.map_err(|problem| explain_conflict(source, problem))?;
                check_prepass(source, &module)?;
            }
        }
    }
    Ok(Compiled {
        settings,
        size,
        user: Some(user),
        imported,
        fragment,
        vertex,
        has_own_fragment: declared.has_fragment,
    })
}

fn declared_in(source: &str) -> Result<Declared, ShaderMaterialError> {
    let unit = source.parse::<TranslationUnit>().map_err(|error| {
        let start = error.span.start.min(source.len());
        let message = error.error.to_string();
        let message = message.split(", expected `").next().unwrap_or_default();
        ShaderMaterialError {
            message: message.to_owned(),
            line: Some(line_at(source, start)),
        }
    })?;
    let mut declared = Declared::default();
    for declaration in &unit.global_declarations {
        match declaration.node() {
            GlobalDeclaration::Declaration(variable) => {
                let name = variable.ident.to_string();
                let binding = variable.attributes.iter().find_map(|it| match it.node() {
                    Attribute::Binding(binding) => Some(binding.to_string()),
                    _ => None,
                });
                let Some(binding) = binding else {
                    declared.has_defaults |= name == DEFAULTS;
                    continue;
                };
                let number = binding.trim_end_matches('u').parse::<u32>().ok();
                let last = SETTINGS_BINDING + 2 * TEXTURES;
                let Some(number) = number.filter(|it| (SETTINGS_BINDING..=last).contains(it))
                else {
                    return Err(format!(
                        "`{name}` is at binding {binding}. Use {SETTINGS_BINDING} for the settings, and {} to {last} for \
                        textures and their samplers",
                        SETTINGS_BINDING + 1,
                    )
                    .into());
                };
                declared.bindings.push((number, name));
            }
            GlobalDeclaration::Function(function) => {
                match &*function.ident.to_string() {
                    "surface" => declared.has_surface = true,
                    "displace" => declared.has_displace = true,
                    _ => {}
                }
                for attribute in &function.attributes {
                    match attribute.node() {
                        Attribute::Fragment => declared.has_fragment = true,
                        Attribute::Vertex => {
                            let message =
                                "Use a function `displace` to move vertices, and no vertex shader";
                            return Err(message.to_owned().into());
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    if declared.has_fragment && declared.has_surface {
        let message = "The shader has both a function `surface` and a fragment shader";
        return Err(message.to_owned().into());
    }
    if !declared.has_fragment && !declared.has_surface && !declared.has_displace {
        let message = "The shader needs a function `surface` or `displace`, or a fragment shader";
        return Err(message.to_owned().into());
    }
    Ok(declared)
}

/// Copies of a file and of the project files it imports, which stay as they are when the files change.
struct Copies {
    user: Shader,
    /// The path of the module of `user`.
    module: String,
    imported: Vec<Shader>,
}

impl Copies {
    fn of(
        shader: &Shader,
        library: &[(AssetId<Shader>, &Shader)],
        version: u32,
    ) -> Result<Self, ShaderMaterialError> {
        let folder = format!("shader_material_{version}");
        let (user, module) = match &shader.import_path {
            ShaderImport::AssetPath(path) => {
                let module = path.split('/').filter(|segment| !segment.is_empty());
                let module = format!(
                    "package::{folder}::{}",
                    module.collect::<Vec<_>>().join("::")
                );
                (moved(shader, path, &folder), module)
            }
            ShaderImport::Custom(path) => {
                let module = match path.rsplit_once("::") {
                    Some((parent, _)) => format!("{parent}::{folder}"),
                    None => folder.clone(),
                };
                let mut user = shader.clone();
                user.import_path = ShaderImport::Custom(module.clone());
                (user, module)
            }
        };
        if let Some(name) = module.split("::").find(|segment| !is_name(segment)) {
            return Err(format!(
                "`{name}` cannot be imported. Use only letters, digits and underscores for the names of files and folders"
            )
            .into());
        }

        let mut found = vec![shader];
        let mut next = 0;
        while let Some(importer) = found.get(next).copied() {
            next += 1;
            for (_, file) in library {
                let is_file = matches!(file.import_path, ShaderImport::AssetPath(_));
                let is_known = |file: &Shader| {
                    let mut found = found.iter();
                    found.any(|known| known.import_path == file.import_path)
                };
                if is_file && importer.imports.contains(&file.import_path) && !is_known(file) {
                    found.push(file);
                }
            }
        }
        let is_moved = matches!(shader.import_path, ShaderImport::AssetPath(_));
        let imported = found.iter().skip(1).filter(|_| is_moved);
        let imported = imported.filter_map(|file| match &file.import_path {
            ShaderImport::AssetPath(path) => Some(moved(file, path, &folder)),
            ShaderImport::Custom(_) => None,
        });
        Ok(Self {
            user,
            module,
            imported: imported.collect(),
        })
    }
}

/// A copy of the file `shader` with the import path `path` that is in `folder`, like all files it imports.
fn moved(shader: &Shader, path: &str, folder: &str) -> Shader {
    const ROOT: &str = "package::";
    let Source::Wesl(source) = &shader.source else {
        return shader.clone();
    };
    let mut text = String::with_capacity(source.len());
    let mut rest = &**source;
    while let Some(place) = rest.find(ROOT) {
        let (before, after) = rest.split_at(place);
        text += before;
        text += ROOT;
        let is_root = !before.ends_with(|it: char| it.is_alphanumeric() || it == '_');
        if is_root {
            text += folder;
            text += "::";
        }
        rest = &after[ROOT.len()..];
    }
    text += rest;
    let mut copy = Shader::from_wesl(text, format!("{folder}{path}.wesl"));
    copy.path = shader.path.clone();
    copy.shader_defs = shader.shader_defs.clone();
    copy.validate_shader = shader.validate_shader.clone();
    copy
}

fn is_name(segment: &str) -> bool {
    let mut letters = segment.chars();
    let is_first = |it: char| it.is_alphabetic() || it == '_';
    letters.next().is_some_and(is_first) && letters.all(|it| it.is_alphanumeric() || it == '_')
}

/// The settings in the struct and the textures of a file, and the size of the struct.
fn settings_of(
    compiler: &mut Compiler,
    declared: &Declared,
    module: &str,
) -> Result<(Vec<ShaderSettingInfo>, u32), Problem> {
    let mut names = declared
        .bindings
        .iter()
        .map(|(_, name)| &**name)
        .collect::<Vec<_>>();
    let mut uses = names
        .iter()
        .map(|name| format!("    _ = {name};\n"))
        .collect::<String>();
    if declared.has_defaults {
        names.push(DEFAULTS);
        uses.push_str("    let defaults = DEFAULTS;\n");
    }
    let text = format!(
        "import {module}::{{{}}};\n@fragment\nfn fragment() -> @location(0) vec4<f32> {{\n{uses}    return vec4(0.0);\n}}\n",
        names.join(", "),
    );
    let id = compiler.add(Shader::from_wesl(text, "shader_material/settings.wesl"));
    let found = compiler.compile(id, &[group_def()])?;

    let mut settings = Vec::new();
    let mut size = 0;
    for (number, name) in &declared.bindings {
        let variable = found.global_variables.iter().map(|(_, variable)| variable);
        let mut variable = variable.filter(|variable| {
            variable.binding.as_ref().is_some_and(|it| {
                it.group == MATERIAL_BIND_GROUP_INDEX as u32 && it.binding == *number
            })
        });
        let Some(variable) = variable.next() else {
            return Err(format!("`{name}` is not in the group of the material").into());
        };
        match &found.types[variable.ty].inner {
            TypeInner::Struct { members, span }
                if *number == SETTINGS_BINDING && variable.space == naga::AddressSpace::Uniform =>
            {
                size = *span;
                let defaults = defaults_in(&found, declared, variable.ty)?;
                for member in members {
                    let name = member.name.clone().unwrap_or_default();
                    let ty = setting_type(&found.types[member.ty].inner)
                        .ok_or_else(|| format!("The type of `{name}` cannot be set in a material. Use `f32`, `i32`, `u32` or a vector of `f32`"))?;
                    let default = defaults.get(&*name).cloned();
                    settings.push(ShaderSettingInfo {
                        default: ty.value_of(&default.unwrap_or_default()),
                        name,
                        ty,
                        place: member.offset,
                    });
                }
            }
            TypeInner::Image {
                dim: naga::ImageDimension::D2,
                arrayed: false,
                class:
                    naga::ImageClass::Sampled {
                        kind: ScalarKind::Float,
                        multi: false,
                    },
            } if *number > SETTINGS_BINDING && (*number - SETTINGS_BINDING) % 2 == 1 => {
                settings.push(ShaderSettingInfo {
                    name: name.clone(),
                    ty: ShaderSettingType::Texture,
                    default: ShaderSettingType::Texture.value_of(&[]),
                    place: *number,
                });
            }
            TypeInner::Sampler { comparison: false }
                if *number > SETTINGS_BINDING && (*number - SETTINGS_BINDING).is_multiple_of(2) => {
            }
            _ => {
                return Err(format!(
                    "`{name}` at binding {number} has the wrong type. {SETTINGS_BINDING} is for a `var<uniform>` \
                    with the struct of the settings, the odd numbers after it are for a `texture_2d<f32>` and the even ones for its `sampler`"
                )
                .into());
            }
        }
    }
    Ok((settings, size))
}

/// The numbers of each field in the constant with the defaults, which has to be of the type `ty`.
fn defaults_in(
    module: &Module,
    declared: &Declared,
    ty: naga::Handle<naga::Type>,
) -> Result<HashMap<String, Vec<f64>>, ShaderMaterialError> {
    if !declared.has_defaults {
        return Ok(HashMap::default());
    }
    let constant = module.constants.iter().map(|(_, constant)| constant);
    let mut constant = constant.filter(|constant| constant.ty == ty);
    let init = constant.next_back();
    let init = init.map(|constant| &module.global_expressions[constant.init]);
    let Some(init) = init else {
        let message = "`DEFAULTS` has to be of the same type as the settings";
        return Err(message.to_owned().into());
    };
    let TypeInner::Struct { members, .. } = &module.types[ty].inner else {
        return Ok(HashMap::default());
    };
    let Expression::Compose { components, .. } = init else {
        return Ok(HashMap::default());
    };
    let fields = members.iter().zip(components).filter_map(|(member, it)| {
        let mut numbers = Vec::new();
        numbers_in(module, *it, &mut numbers)?;
        Some((member.name.clone()?, numbers))
    });
    Ok(fields.collect())
}

fn numbers_in(
    module: &Module,
    expression: naga::Handle<Expression>,
    numbers: &mut Vec<f64>,
) -> Option<()> {
    match &module.global_expressions[expression] {
        Expression::Literal(literal) => numbers.push(match *literal {
            Literal::F32(value) => value.into(),
            Literal::AbstractFloat(value) => value,
            Literal::I32(value) => value.into(),
            Literal::U32(value) => value.into(),
            Literal::AbstractInt(value) => value as f64,
            _ => return None,
        }),
        Expression::Compose { components, .. } => {
            for component in components {
                numbers_in(module, *component, numbers)?;
            }
        }
        Expression::Splat { size, value } => {
            for _ in 0..*size as usize {
                numbers_in(module, *value, numbers)?;
            }
        }
        Expression::Constant(constant) => {
            numbers_in(module, module.constants[*constant].init, numbers)?;
        }
        Expression::ZeroValue(ty) => {
            let count = match &module.types[*ty].inner {
                TypeInner::Scalar(_) => 1,
                TypeInner::Vector { size, .. } => *size as usize,
                _ => return None,
            };
            numbers.extend(core::iter::repeat_n(0.0, count));
        }
        _ => return None,
    }
    Some(())
}

fn setting_type(ty: &TypeInner) -> Option<ShaderSettingType> {
    use naga::VectorSize;
    let is_float = |scalar: &naga::Scalar| *scalar == naga::Scalar::F32;
    Some(match ty {
        TypeInner::Scalar(naga::Scalar::F32) => ShaderSettingType::Float,
        TypeInner::Scalar(naga::Scalar::I32) => ShaderSettingType::Int,
        TypeInner::Scalar(naga::Scalar::U32) => ShaderSettingType::UInt,
        TypeInner::Vector { size, scalar } if is_float(scalar) => match size {
            VectorSize::Bi => ShaderSettingType::Vec2,
            VectorSize::Tri => ShaderSettingType::Vec3,
            VectorSize::Quad => ShaderSettingType::Vec4,
        },
        _ => return None,
    })
}

fn group_def() -> ShaderDefVal {
    ShaderDefVal::UInt(
        "MATERIAL_BIND_GROUP".into(),
        MATERIAL_BIND_GROUP_INDEX as u32,
    )
}

/// The definitions for a mesh with normals and texture coordinates in the main pass.
fn mesh_defs() -> Vec<ShaderDefVal> {
    let mut defs = [
        "MESH_PIPELINE",
        "VERTEX_OUTPUT_INSTANCE_INDEX",
        "VERTEX_POSITIONS",
        "VERTEX_NORMALS",
        "VERTEX_UVS",
        "VERTEX_UVS_A",
        "AVAILABLE_STORAGE_BUFFER_BINDINGS__GE_3",
        "AVAILABLE_STORAGE_BUFFER_BINDINGS__GE_6",
    ]
    .map(ShaderDefVal::from)
    .to_vec();
    defs.push(group_def());
    defs.push(ShaderDefVal::UInt(
        "AVAILABLE_STORAGE_BUFFER_BINDINGS".into(),
        8,
    ));
    defs
}

/// The definitions for the kinds of prepass and for shadow maps.
const PREPASSES: [&[&str]; 3] = [
    &["PREPASS_PIPELINE", "DEPTH_PREPASS", "MAY_DISCARD"],
    &[
        "PREPASS_PIPELINE",
        "DEPTH_PREPASS",
        "NORMAL_PREPASS",
        "NORMAL_PREPASS_OR_DEFERRED_PREPASS",
        "MOTION_VECTOR_PREPASS",
        "MOTION_VECTOR_PREPASS_OR_DEFERRED_PREPASS",
        "PREPASS_FRAGMENT",
        "MAY_DISCARD",
    ],
    &[
        "PREPASS_PIPELINE",
        "NORMAL_PREPASS_OR_DEFERRED_PREPASS",
        "MOTION_VECTOR_PREPASS_OR_DEFERRED_PREPASS",
        "DEFERRED_PREPASS",
        "PREPASS_FRAGMENT",
    ],
];

/// The error for the variable `name` of the compiled shader, which ends with its name in `source`.
fn missing_in_prepass(source: &str, name: &str) -> ShaderMaterialError {
    let written = words(source)
        .into_iter()
        .filter(|word| name.ends_with(word));
    let name = written.max_by_key(|word| word.len()).unwrap_or(name);
    format!(
        "`{name}` cannot be used, since shadow maps and prepasses do not have it. The argument `time` has the time"
    )
    .into()
}

/// A variable of the main pass can have the same binding as one of the prepass.
fn explain_conflict(source: &str, problem: Problem) -> Problem {
    if let Problem::Error(error) = &problem
        && error.message.contains("conflict with other resource")
        && let Some((_, line)) = error.message.rsplit_once('\n')
        && let Some((name, _)) = line.split_once(':')
    {
        return missing_in_prepass(source, name).into();
    }
    problem
}

/// Refuses a shader that uses what the view does not have in a prepass.
fn check_prepass(source: &str, module: &Module) -> Result<(), ShaderMaterialError> {
    const KNOWN: [(u32, &str); 3] = [(0, "View"), (1, "Globals"), (2, "PreviousViewUniforms")];
    for (_, variable) in module.global_variables.iter() {
        let Some(binding) = variable.binding.filter(|binding| binding.group < 2) else {
            continue;
        };
        let ty = module.types[variable.ty]
            .name
            .as_deref()
            .unwrap_or_default();
        let is_known =
            |(number, name): &(u32, &str)| *number == binding.binding && ty.ends_with(name);
        if binding.group == 0 && KNOWN.iter().any(is_known) {
            continue;
        }
        let name = variable.name.as_deref().unwrap_or_default();
        return Err(missing_in_prepass(source, name));
    }
    Ok(())
}

/// Compiles shaders without a graphics card.
struct Compiler<'a> {
    source: &'a str,
    cache: ShaderCache<Module, ()>,
}

impl<'a> Compiler<'a> {
    fn new<'b>(
        source: &'a str,
        library: impl Iterator<Item = (AssetId<Shader>, &'b Shader)>,
    ) -> Self {
        let mut cache = ShaderCache::new((), |(), source, _| load_module(source));
        for (id, shader) in library {
            cache.set_shader(id, shader.clone());
        }
        Self { source, cache }
    }

    fn add(&mut self, shader: Shader) -> AssetId<Shader> {
        let id = AssetId::from(bevy_asset::uuid::Uuid::new_v4());
        self.cache.set_shader(id, shader);
        id
    }

    fn compile(
        &mut self,
        id: AssetId<Shader>,
        defs: &[ShaderDefVal],
    ) -> Result<alloc::sync::Arc<Module>, Problem> {
        self.cache.get(0, id, defs).map_err(|error| match error {
            ShaderCacheError::ProcessShaderError(message) => short(&message).into(),
            ShaderCacheError::CreateShaderModule(text) => {
                let (message, code) = text.rsplit_once('\n').unwrap_or((&text, ""));
                let line = line_like(self.source, code);
                let message = match line.is_some() || code.is_empty() {
                    true => message.to_owned(),
                    false => text.clone(),
                };
                ShaderMaterialError { message, line }.into()
            }
            ShaderCacheError::ShaderImportNotYetAvailable => Problem::Import,
            error => short(&error.to_string()).into(),
        })
    }
}

/// The first line of an error with its place, without the list of everything else that could stand there.
fn short(text: &str) -> String {
    let message = text.lines().next().unwrap_or_default();
    let message = message.strip_prefix("error: ").unwrap_or(message);
    let message = match message
        .strip_prefix("chars ")
        .and_then(|it| it.split_once(": "))
    {
        Some((_, message)) => message,
        None => message,
    };
    let message = message.split(", expected `").next().unwrap_or_default();
    let mut lines = text.lines().map(str::trim_start);
    match lines.find_map(|line| line.strip_prefix("--> ")) {
        Some(place) => format!("{message} in {place}"),
        None => message.to_owned(),
    }
}

/// The error is the message, and the line of the code it is for as the last line.
fn load_module(source: ShaderCacheSource) -> Result<Module, ShaderCacheError> {
    let ShaderCacheSource::Wgsl(text) = source else {
        let message = "SPIR-V cannot be read".to_owned();
        return Err(ShaderCacheError::ProcessShaderError(message));
    };
    let refuse = |message: String, place: Option<naga::SourceLocation>| {
        let line = place.and_then(|place| text.lines().nth(place.line_number as usize - 1));
        let line = line.unwrap_or_default().trim();
        ShaderCacheError::CreateShaderModule(format!("{message}\n{line}"))
    };
    let module = wgsl::parse_str(&text)
        .map_err(|error| refuse(error.message().to_owned(), error.location(&text)))?;
    Validator::new(ValidationFlags::all(), Capabilities::all())
        .validate(&module)
        .map_err(|error| {
            let mut cause: &dyn core::error::Error = error.as_inner();
            while let Some(source) = cause.source() {
                cause = source;
            }
            let spans = error.spans().filter_map(|(span, _)| span.to_range());
            let place = spans.min_by_key(ExactSizeIterator::len);
            let place = place.map(|place| naga::Span::from(place).location(&text));
            refuse(cause.to_string(), place)
        })?;
    Ok(module)
}

fn line_at(source: &str, place: usize) -> u32 {
    let before = &source.as_bytes()[..place];
    before.iter().filter(|byte| **byte == b'\n').count() as u32 + 1
}

/// The only line of `source` with the same code as `line`, which comes from the compiled shader. Names have a prefix
/// there, and brackets can differ.
fn line_like(source: &str, line: &str) -> Option<u32> {
    let wanted = words(line);
    let is_same = |written: &[&str]| {
        written.len() == wanted.len()
            && written.iter().zip(&wanted).all(|(written, compiled)| {
                compiled.strip_suffix(written).is_some_and(|prefix| {
                    prefix.is_empty() || prefix.ends_with(|it: char| it == '_' || it.is_numeric())
                })
            })
    };
    let mut lines = source.lines().zip(1..);
    let mut found = lines.by_ref().filter(|(line, _)| is_same(&words(line)));
    let (_, number) = found.next().filter(|_| !wanted.is_empty())?;
    found.next().is_none().then_some(number)
}

/// The names, numbers and signs in a line of code, without spaces, brackets and the modules of names.
fn words(line: &str) -> Vec<&str> {
    let line = line.split("//").next().unwrap_or_default();
    let is_name = |it: char| it.is_alphanumeric() || it == '_';
    let mut words = Vec::new();
    let mut rest = line;
    while let Some(first) = rest.chars().next() {
        let end = match is_name(first) {
            true => rest.find(|it| !is_name(it)).unwrap_or(rest.len()),
            false => first.len_utf8(),
        };
        let (word, after) = rest.split_at(end);
        rest = after;
        if let Some(after) = rest.strip_prefix("::") {
            rest = after;
        } else if !word.trim().is_empty() && !"();".contains(word) {
            words.push(word);
        }
    }
    words
}
