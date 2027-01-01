use alloc::{
    borrow::ToOwned,
    format,
    string::{String, ToString},
    vec::Vec,
};
use std::fs;

use bevy_asset::{
    meta::{AssetAction, AssetMeta, AssetMetaDyn},
    AssetServer,
};
use bevy_ecs::prelude::*;
use bevy_image::{
    ImageAddressMode, ImageLoader, ImageLoaderSettings, ImageSampler, ImageSamplerDescriptor,
};
use bevy_inspector::details_panel::{FieldEntry, FieldValue};
use bevy_log::warn;
use bevy_ui_widgets::NumericValue;

use super::sections::{field_name, is_texture, transform_of};
use crate::{files::name_of, ProjectFiles};

/// The endings of images that the settings beside them are for.
const IMAGES: [&str; 8] = ["png", "jpg", "jpeg", "webp", "tga", "bmp", "tif", "tiff"];

/// What an image of a set of textures is for, by the words at the end of its name. Longer names come
/// before those they end with.
const ROLES: [(Role, &[&str]); 10] = [
    (
        Role::Packed,
        &[
            "occlusionroughnessmetallic",
            "occlusionroughmetal",
            "roughmetal",
            "metallicroughness",
            "roughnessmetallic",
            "metalroughness",
            "metalrough",
            "orm",
            "arm",
            "mr",
        ],
    ),
    (
        Role::FlippedNormal,
        &["normaldx", "normaldirectx", "nordx", "nrmdx"],
    ),
    (
        Role::Normal,
        &[
            "normalgl",
            "normalopengl",
            "norgl",
            "nrmgl",
            "normalmap",
            "normals",
            "normal",
            "norm",
            "nrm",
            "nor",
            "n",
        ],
    ),
    (
        Role::BaseColor,
        &[
            "basecolor",
            "basecolour",
            "albedo",
            "diffuse",
            "diff",
            "color",
            "colour",
            "col",
            "base",
        ],
    ),
    (Role::Roughness, &["roughness", "rough"]),
    (Role::Metallic, &["metallic", "metalness", "metal"]),
    (
        Role::Occlusion,
        &["ambientocclusion", "occlusion", "occ", "ao"],
    ),
    (Role::Emissive, &["emissive", "emission", "emit", "glow"]),
    (Role::Depth, &["depth"]),
    (
        Role::Unused,
        &[
            "height",
            "displacement",
            "disp",
            "bump",
            "opacity",
            "alpha",
            "glossiness",
            "gloss",
            "specular",
            "spec",
        ],
    ),
];

/// What an image of a set of textures is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Role {
    BaseColor,
    Normal,
    /// A normal map whose green channel points down.
    FlippedNormal,
    /// Roughness is in the green channel, metallic in the blue one, and occlusion may be in the red one.
    Packed,
    Roughness,
    Metallic,
    Occlusion,
    Emissive,
    Depth,
    /// The material has no texture like it.
    Unused,
}

/// The name of the set that the image at `path` is part of, and what it is for.
fn part_of_set(path: &str) -> Option<(String, Role)> {
    let (stem, ending) = path.rsplit_once('.')?;
    if !is_image(ending) {
        return None;
    }
    let folder = stem.len() - name_of(stem).len();
    let mut words = stem[folder..]
        .split(['_', '-', ' ', '.'])
        .map(str::to_lowercase)
        .collect::<Vec<_>>();
    // The size and the number of a variation are after what the image is for.
    let is_size = |word: &String| {
        let digits = word.strip_suffix('k').unwrap_or(word);
        !digits.is_empty() && digits.chars().all(|digit| digit.is_ascii_digit())
    };
    while words.len() > 1 && words.last().is_some_and(is_size) {
        words.pop();
    }
    for count in (1..=words.len().min(3)).rev() {
        let (name, end) = words.split_at(words.len() - count);
        let end = end.concat();
        let role = ROLES.iter().find(|(_, names)| names.contains(&&*end));
        if let Some((role, _)) = role {
            return Some((format!("{}{}", &stem[..folder], name.join("_")), *role));
        }
    }
    let last = words.pop()?;
    let original = stem.rsplit(['_', '-', ' ', '.', '/']).next()?;
    let names = ROLES
        .iter()
        .flat_map(|(role, names)| names.iter().map(|name| (*role, *name)));
    // In a name such as `StoneNormal` the last word starts with a capital letter.
    let (role, name) = names
        .filter(|(_, name)| last.len() > name.len() && last.ends_with(name))
        .filter(|(_, name)| {
            let start = original.len().checked_sub(name.len());
            let word = start.and_then(|start| original.get(start..));
            word.and_then(|word| word.chars().next())
                .is_some_and(char::is_uppercase)
        })
        .max_by_key(|(_, name)| name.len())?;
    words.push(last[..last.len() - name.len()].to_owned());
    Some((format!("{}{}", &stem[..folder], words.join("_")), role))
}

fn is_image(ending: &str) -> bool {
    let ending = ending.to_lowercase();
    IMAGES.contains(&&*ending) || matches!(&*ending, "exr" | "hdr" | "ktx2" | "dds")
}

/// The name that a material made of the image at `path` gets.
pub(super) fn name_of_set(path: &str) -> String {
    match part_of_set(path) {
        Some((name, _)) if !name_of(&name).is_empty() => name,
        _ => {
            let end = path.rsplit_once('.').map_or(path, |(name, _)| name);
            end.to_owned()
        }
    }
}

/// The images that belong together with the one at `path`, which is one of them.
pub(super) fn images_of_set(world: &World, path: &str) -> Vec<String> {
    let Some((set, _)) = part_of_set(path) else {
        return Vec::from([path.to_owned()]);
    };
    let files = world.resource::<ProjectFiles>().read_files();
    let images = files.into_iter().map(|file| file.path);
    let mut images = images
        .filter(|image| part_of_set(image).is_some_and(|(of, _)| of == set))
        .collect::<Vec<_>>();
    if !images.iter().any(|image| image == path) {
        images.push(path.to_owned());
    }
    images
}

/// The fields of a material to set for a set of textures, and the images that have no place in it.
#[derive(Debug, Default, PartialEq)]
pub(super) struct TextureSet {
    pub(super) fields: Vec<(String, FieldValue)>,
    pub(super) left_out: Vec<String>,
}

/// Finds the field for each of `images` among `entries`, the fields of a material.
pub(super) fn texture_set(images: &[String], entries: &[FieldEntry]) -> TextureSet {
    let mut set = TextureSet::default();
    let field = |name: &str| {
        let mut fields = entries.iter();
        fields.find(|entry| field_name(&entry.path) == name)
    };
    let roles = images.iter().map(|image| {
        let role = part_of_set(image).map(|(_, role)| role);
        // A single image without such a word in its name is what the material looks like.
        let is_lone = images.len() == 1;
        (image, role.or(is_lone.then_some(Role::BaseColor)))
    });
    let roles = roles.collect::<Vec<_>>();
    let has = |role: Role| roles.iter().any(|(_, other)| *other == Some(role));
    let mut used = Vec::new();
    for (image, role) in &roles {
        let texture = match role {
            Some(Role::BaseColor) => "base_color_texture",
            Some(Role::Normal) => "normal_map_texture",
            Some(Role::FlippedNormal) if !has(Role::Normal) => "normal_map_texture",
            Some(Role::Packed) => "metallic_roughness_texture",
            Some(Role::Roughness) if !has(Role::Packed) => "metallic_roughness_texture",
            Some(Role::Occlusion) => "occlusion_texture",
            Some(Role::Emissive) => "emissive_texture",
            Some(Role::Depth) => "depth_map",
            _ => "",
        };
        let place = field(texture).filter(|_| !used.contains(&texture));
        let Some((entry, asset_type)) = place.and_then(|entry| match &entry.value {
            FieldValue::Asset { asset_type, .. } => Some((entry, asset_type.clone())),
            _ => None,
        }) else {
            set.left_out.push((*image).clone());
            continue;
        };
        used.push(texture);
        let texture = |path: &str| FieldValue::Asset {
            asset_type: asset_type.clone(),
            path: Some(path.to_owned()),
            value: None,
        };
        set.fields.push((entry.path.clone(), texture(image)));
        let mut add = |name: &str, value: FieldValue| {
            if let Some(entry) = field(name) {
                set.fields.push((entry.path.clone(), value));
            }
        };
        let number = |value| FieldValue::Number(NumericValue::F32(value));
        match role {
            Some(Role::Packed) => {
                add("perceptual_roughness", number(1.0));
                add("metallic", number(1.0));
                let name = part_of_set(image).map(|_| image.to_lowercase());
                let has_occlusion = name.is_some_and(|name| {
                    let words = name.rsplit(['_', '-', ' ', '.']).skip(1);
                    words.take(2).any(|word| {
                        word.ends_with("orm") || word.ends_with("arm") || word.contains("occlusion")
                    })
                });
                if has_occlusion && !has(Role::Occlusion) {
                    add("occlusion_texture", texture(image));
                }
            }
            // The blue channel of a gray image is no measure for metal.
            Some(Role::Roughness) => {
                add("perceptual_roughness", number(1.0));
                add("metallic", number(0.0));
            }
            Some(Role::Normal) => add("flip_normal_map_y", FieldValue::Bool(false)),
            Some(Role::FlippedNormal) => add("flip_normal_map_y", FieldValue::Bool(true)),
            Some(Role::Emissive) => add(
                "emissive",
                FieldValue::Color(bevy_color::Color::linear_rgb(1.0, 1.0, 1.0)),
            ),
            _ => {}
        }
    }
    set
}

/// Writes the settings beside the images of a material whose fields are `entries`: those whose pixels are
/// numbers are read as linear, and the images of a material that is tiled are repeated.
pub(crate) fn settle_images(world: &mut World, entries: &[FieldEntry]) {
    let is_repeated = transform_of(entries).is_some_and(|transform| transform.is_set());
    let images = entries.iter().filter_map(|entry| match &entry.value {
        FieldValue::Asset {
            path: Some(path), ..
        } if is_texture(entry) => Some((path.clone(), entry.annotations.linear_image)),
        _ => None,
    });
    for (path, is_linear) in images.collect::<Vec<_>>() {
        match settle_image(world, &path, is_linear, is_repeated) {
            Ok(true) => {
                if let Some(assets) = world.get_resource::<AssetServer>() {
                    assets.reload(path);
                }
            }
            Ok(false) => {}
            Err(error) => warn!("The settings of {path} cannot be written: {error}"),
        }
    }
}

/// Returns whether the settings were changed.
fn settle_image(
    world: &World,
    path: &str,
    is_linear: bool,
    is_repeated: bool,
) -> Result<bool, String> {
    let ending = path.rsplit('.').next().unwrap_or_default().to_lowercase();
    let is_file = !path.contains('#') && !path.contains("://");
    let Some(files) = world.get_resource::<ProjectFiles>() else {
        return Ok(false);
    };
    if !is_file || !IMAGES.contains(&&*ending) || !files.place(path).is_file() {
        return Ok(false);
    }
    let file = files.place(&format!("{path}.meta"));
    let mut meta = match fs::read(&file) {
        Ok(bytes) => {
            AssetMeta::<ImageLoader, ()>::deserialize(&bytes).map_err(|error| error.to_string())?
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            AssetMeta::new(AssetAction::Load {
                loader: core::any::type_name::<ImageLoader>().to_owned(),
                settings: ImageLoaderSettings::default(),
            })
        }
        Err(error) => return Err(error.to_string()),
    };
    let AssetAction::Load { settings, .. } = &mut meta.asset else {
        return Ok(false);
    };
    let is_clamped = match &settings.sampler {
        ImageSampler::Default => true,
        ImageSampler::Descriptor(sampler) => {
            let modes = [sampler.address_mode_u, sampler.address_mode_v];
            modes.contains(&ImageAddressMode::ClampToEdge)
        }
    };
    let has_to_repeat = is_repeated && is_clamped;
    if settings.is_srgb != is_linear && !has_to_repeat {
        return Ok(false);
    }
    settings.is_srgb = !is_linear;
    if has_to_repeat {
        let mut sampler = match &settings.sampler {
            ImageSampler::Default => ImageSamplerDescriptor::linear(),
            ImageSampler::Descriptor(sampler) => sampler.clone(),
        };
        for mode in [&mut sampler.address_mode_u, &mut sampler.address_mode_v] {
            if *mode == ImageAddressMode::ClampToEdge {
                *mode = ImageAddressMode::Repeat;
            }
        }
        settings.sampler = ImageSampler::Descriptor(sampler);
    }
    fs::write(&file, meta.serialize()).map_err(|error| error.to_string())?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_are_sorted_by_the_end_of_their_name() {
        for (path, set, role) in [
            ("rock/stone_albedo.png", "rock/stone", Role::BaseColor),
            ("stone_base_color.png", "stone", Role::BaseColor),
            ("old_wall_nor_gl_2k.jpg", "old_wall", Role::Normal),
            ("old_wall_nor_dx_2k.jpg", "old_wall", Role::FlippedNormal),
            ("old_wall_arm_2k.jpg", "old_wall", Role::Packed),
            ("Bricks_1K-PNG_Color.png", "bricks_1k_png", Role::BaseColor),
            ("StoneNormal.png", "stone", Role::Normal),
            ("stone-Roughness.png", "stone", Role::Roughness),
            ("stone_ao.png", "stone", Role::Occlusion),
            ("stone_height.png", "stone", Role::Unused),
        ] {
            assert_eq!(part_of_set(path), Some((set.to_owned(), role)), "{path}");
        }
        for path in ["stone.png", "charm.png", "stone_normal.txt"] {
            assert_eq!(part_of_set(path), None, "{path}");
        }
    }
}
