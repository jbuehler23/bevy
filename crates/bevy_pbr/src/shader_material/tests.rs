use std::{fs, path::Path};

use bevy_asset::AssetId;
use bevy_math::{Vec2, Vec4};
use bevy_shader::{Shader, ShaderDefVal, ShaderImport};

use super::{
    compile::{compile, Compiled, ShaderMaterialError},
    ShaderSettingType, ShaderValue,
};

const BRICK: &str = "
import bevy_pbr::render::pbr_types::PbrInput;

struct Brick {
    brick_color: vec4<f32>,
    mortar_color: vec4<f32>,
    mortar_width: f32,
    bricks: vec2<f32>,
}

const DEFAULTS = Brick(vec4(0.45, 0.12, 0.06, 1.0), vec4(0.7), 0.05, vec2(6.0, 12.0));

@group(constants::MATERIAL_BIND_GROUP) @binding(100) var<uniform> brick: Brick;

fn surface(input: PbrInput, uv: vec2<f32>, time: f32) -> PbrInput {
    var out = input;
    let place = fract(uv * brick.bricks);
    let is_mortar = min(place.x, place.y) < brick.mortar_width;
    out.material.base_color = select(brick.brick_color, brick.mortar_color, is_mortar);
    return out;
}
";

fn library() -> Vec<(AssetId<Shader>, Shader)> {
    fn read(folder: &Path, name: &str, shaders: &mut Vec<(AssetId<Shader>, Shader)>) {
        for entry in fs::read_dir(folder).unwrap().flatten() {
            let path = entry.path();
            let name = format!("{name}/{}", entry.file_name().to_string_lossy());
            if path.is_dir() {
                read(&path, &name, shaders);
            } else if name.ends_with(".wesl") && !name.contains("/shader_material/") {
                let is_view = name.ends_with("/mesh_view_types.wesl");
                let mut shader = Shader::from_wesl(fs::read_to_string(path).unwrap(), name);
                if is_view {
                    shader.shader_defs = [
                        ("MAX_DIRECTIONAL_LIGHTS", crate::MAX_DIRECTIONAL_LIGHTS),
                        ("MAX_CASCADES_PER_LIGHT", crate::MAX_CASCADES_PER_LIGHT),
                        ("MAX_RECT_LIGHTS", crate::MAX_RECT_LIGHTS),
                    ]
                    .map(|(name, value)| ShaderDefVal::UInt(name.into(), value as u32))
                    .to_vec();
                }
                shaders.push((bevy_asset::uuid::Uuid::new_v4().into(), shader));
            }
        }
    }
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut shaders = Vec::new();
    for name in ["bevy_pbr", "bevy_render", "bevy_core_pipeline"] {
        let folder = crates.join(name).join("src");
        read(&folder, &format!("embedded://{name}"), &mut shaders);
    }
    shaders
}

fn import(source: &str) -> Result<Compiled, ShaderMaterialError> {
    let shader = Shader::from_wesl(source.to_owned(), "shaders/brick.wesl");
    let library = library();
    compile(
        &shader,
        library.iter().map(|(id, shader)| (*id, shader)),
        1,
        true,
    )
    .map_err(Into::into)
}

/// Compiles `source` beside the file `shaders/helper.wesl`.
fn import_with(source: &str, helper: &str) -> Result<Compiled, ShaderMaterialError> {
    let shader = Shader::from_wesl(source.to_owned(), "shaders/brick.wesl");
    let helper = Shader::from_wesl(helper.to_owned(), "shaders/helper.wesl");
    let mut library = library();
    library.push((bevy_asset::uuid::Uuid::new_v4().into(), helper));
    let library = library.iter().map(|(id, shader)| (*id, shader));
    compile(&shader, library, 1, true).map_err(Into::into)
}

fn error(source: &str) -> ShaderMaterialError {
    import(source).expect_err("the shader is refused")
}

#[test]
fn settings_have_the_names_types_and_defaults_of_the_struct() {
    let compiled = import(BRICK).unwrap();
    let settings = compiled.settings.iter();
    let settings = settings.map(|it| (&*it.name, it.ty, it.default.clone(), it.place));
    assert_eq!(
        settings.collect::<Vec<_>>(),
        [
            (
                "brick_color",
                ShaderSettingType::Vec4,
                ShaderValue::Vec4(Vec4::new(0.45, 0.12, 0.06, 1.0)),
                0
            ),
            (
                "mortar_color",
                ShaderSettingType::Vec4,
                ShaderValue::Vec4(Vec4::splat(0.7)),
                16
            ),
            (
                "mortar_width",
                ShaderSettingType::Float,
                ShaderValue::Float(0.05),
                32
            ),
            (
                "bricks",
                ShaderSettingType::Vec2,
                ShaderValue::Vec2(Vec2::new(6.0, 12.0)),
                40
            ),
        ]
    );
    assert_eq!(compiled.size, 48);
}

#[test]
fn settings_without_defaults_start_at_zero() {
    let source = BRICK.lines().filter(|line| !line.contains("DEFAULTS"));
    let compiled = import(&source.collect::<Vec<_>>().join("\n")).unwrap();
    assert_eq!(compiled.settings[2].default, ShaderValue::Float(0.0));
}

#[test]
fn a_syntax_error_has_its_line() {
    let error = error(&BRICK.replace("var out = input;", "var out = = input;"));
    assert_eq!(error.line, Some(16), "{error}");
    assert_eq!(error.message, "unexpected token `=`");
}

#[test]
fn a_type_error_has_its_line() {
    let error = error(&BRICK.replace("fract(uv * brick.bricks)", "fract(uv * brick.brick_color)"));
    assert_eq!(error.line, Some(17), "{error}");
}

#[test]
fn a_binding_that_the_material_does_not_have_is_refused() {
    let error = error(&BRICK.replace("@binding(100)", "@binding(120)"));
    assert!(error.message.contains("binding 120"), "{error}");
}

#[test]
fn a_shader_without_known_functions_is_refused() {
    let error = error(&BRICK.replace("fn surface", "fn surfaces"));
    assert!(error.message.contains("needs a function"), "{error}");
}

#[test]
fn a_shader_can_move_vertices_and_use_a_texture() {
    let source = "
struct Grass { sway: f32, rows: i32 }
@group(constants::MATERIAL_BIND_GROUP) @binding(100) var<uniform> grass: Grass;
@group(constants::MATERIAL_BIND_GROUP) @binding(101) var noise: texture_2d<f32>;
@group(constants::MATERIAL_BIND_GROUP) @binding(102) var noise_sampler: sampler;

fn displace(world_position: vec3<f32>, uv: vec2<f32>, time: f32) -> vec3<f32> {
    let gust = textureSampleLevel(noise, noise_sampler, world_position.xz, 0.0).r;
    return world_position + vec3(sin(time) * grass.sway * gust * f32(grass.rows), 0.0, 0.0);
}
";
    let compiled = import(source).unwrap();
    assert!(compiled.vertex.is_some() && compiled.fragment.is_none());
    let names = compiled.settings.iter().map(|it| (&*it.name, it.ty));
    assert_eq!(
        names.collect::<Vec<_>>(),
        [
            ("sway", ShaderSettingType::Float),
            ("rows", ShaderSettingType::Int),
            ("noise", ShaderSettingType::Texture),
        ]
    );
}

#[test]
fn imported_files_are_copied_with_the_shader() {
    for path in ["package::shaders::helper", "super::helper"] {
        let source = format!("import {path}::tint;\n{BRICK}");
        let source = source.replace(
            "return out;",
            "out.material.base_color *= tint();\n    return out;",
        );
        let helper = "fn tint() -> vec4<f32> { return vec4(0.5); }";
        let compiled = import_with(&source, helper).unwrap();
        let [copy] = &*compiled.imported else {
            panic!("one file is imported");
        };
        let place = "/shader_material_1/shaders/helper";
        assert_eq!(copy.import_path, ShaderImport::AssetPath(place.into()));
        let user = compiled.user.unwrap();
        assert!(
            user.imports.contains(&copy.import_path),
            "{:?}",
            user.imports
        );

        let error = import_with(&source, &helper.replace("0.5", "1.0, 2.0"));
        assert!(error.is_err());
        let error = import_with(&source, &helper.replace("return", "return = "));
        let error = error.expect_err("the import has a wrong token").to_string();
        assert!(error.starts_with("unexpected token `=` in "), "{error}");
        let error = import(&source).expect_err("the import is missing");
        assert!(error.message.contains("import"), "{error}");
    }
}

#[test]
fn what_a_prepass_does_not_have_is_refused() {
    for name in ["globals", "lights"] {
        let source = format!("import bevy_pbr::render::mesh_view_bindings::{name};\n{BRICK}");
        let field = match name {
            "globals" => "globals.time",
            _ => "f32(lights.n_directional_lights)",
        };
        let source = source.replace(
            "return out;",
            &format!("out.material.base_color *= {field};\n    return out;"),
        );
        let error = error(&source);
        assert!(error.message.contains(&format!("`{name}`")), "{error}");
    }
}

#[test]
fn settings_in_a_storage_buffer_are_refused() {
    let error = error(&BRICK.replace("var<uniform>", "var<storage, read>"));
    assert!(error.message.contains("var<uniform>"), "{error}");
}

#[test]
fn a_zero_in_the_defaults_keeps_its_place() {
    let source = BRICK.replace("vec4(0.7)", "vec4(vec3<f32>(), 1.0)");
    let compiled = import(&source).unwrap();
    let default = ShaderValue::Vec4(Vec4::new(0.0, 0.0, 0.0, 1.0));
    assert_eq!(compiled.settings[1].default, default);
}
