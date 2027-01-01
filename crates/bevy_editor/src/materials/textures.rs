use alloc::{
    borrow::ToOwned,
    format,
    string::{String, ToString},
    vec::Vec,
};
use core::any::type_name;
use std::{fs, io, path::Path};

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
    find_role(path).map(|(set, role, _)| (set, role))
}

/// The same as [`part_of_set`], with the word that says what the image is for.
fn find_role(path: &str) -> Option<(String, Role, &'static str)> {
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
    let names = ROLES
        .iter()
        .flat_map(|(role, names)| names.iter().map(|name| (*role, *name)));
    for count in (1..=words.len().min(3)).rev() {
        let (name, end) = words.split_at(words.len() - count);
        let end = end.concat();
        let mut names = names.clone();
        if let Some((role, word)) = names.find(|(_, name)| *name == end) {
            return Some((format!("{}{}", &stem[..folder], name.join("_")), role, word));
        }
    }
    let last = words.pop()?;
    let original = stem.rsplit(['_', '-', ' ', '.', '/']).next()?;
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
    Some((
        format!("{}{}", &stem[..folder], words.join("_")),
        role,
        name,
    ))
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
                let has_occlusion = find_role(image).is_some_and(|(_, _, word)| {
                    word == "orm" || word == "arm" || word.starts_with("occlusion")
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

/// What has to be in the settings beside an image.
#[derive(Clone, Copy, Debug, Default)]
struct Wanted {
    is_srgb: Option<bool>,
    is_repeated: bool,
}

/// The images of the material whose fields are `entries`: the field, the path, and whether the pixels are numbers.
fn images_in(entries: &[FieldEntry]) -> impl Iterator<Item = (&str, &str, bool)> {
    entries.iter().filter_map(|entry| match &entry.value {
        FieldValue::Asset {
            path: Some(path), ..
        } if is_texture(entry) => Some((&*entry.path, &**path, entry.annotations.linear_image)),
        _ => None,
    })
}

/// Writes the settings beside the images that were just set for the fields at `assigned`. Those whose pixels are
/// numbers are read as linear, and the images of a material that is tiled are repeated. The fields of the
/// material are `entries`.
pub(crate) fn settle_images(world: &World, entries: &[FieldEntry], assigned: &[String]) {
    let is_repeated = transform_of(entries, None).is_some_and(|transform| transform.is_set());
    let mut settled = Vec::new();
    for (field, path, is_linear) in images_in(entries) {
        if !assigned.iter().any(|assigned| assigned == field) || settled.contains(&path) {
            continue;
        }
        settled.push(path);
        let is_mixed =
            images_in(entries).any(|(_, other, linear)| other == path && linear != is_linear);
        if is_mixed {
            warn!("{path} is used for a color and for numbers, so its settings stay as they are");
        }
        let wanted = Wanted {
            is_srgb: (!is_mixed).then_some(!is_linear),
            is_repeated,
        };
        settle(world, path, wanted);
    }
}

/// Repeats the images of a material whose fields are `entries`, unless their settings say something else.
pub(super) fn repeat_images(world: &World, entries: &[FieldEntry]) {
    let wanted = Wanted {
        is_repeated: true,
        ..Wanted::default()
    };
    let mut settled = Vec::new();
    for (_, path, _) in images_in(entries) {
        if !settled.contains(&path) {
            settled.push(path);
            settle(world, path, wanted);
        }
    }
}

fn settle(world: &World, path: &str, wanted: Wanted) {
    match settle_image(world, path, wanted) {
        Ok(true) => {
            if let Some(assets) = world.get_resource::<AssetServer>() {
                assets.reload(path.to_owned());
            }
        }
        Ok(false) => {}
        Err(error) => warn!("The settings of {path} cannot be written: {error}"),
    }
}

/// Returns whether the settings were changed.
fn settle_image(world: &World, path: &str, wanted: Wanted) -> Result<bool, String> {
    let ending = path.rsplit('.').next().unwrap_or_default().to_lowercase();
    let is_file = !path.contains('#') && !path.contains("://");
    let Some(files) = world.get_resource::<ProjectFiles>() else {
        return Ok(false);
    };
    if !is_file || !IMAGES.contains(&&*ending) || !files.place(path).is_file() {
        return Ok(false);
    }
    let image_loader = type_name::<ImageLoader>();
    let file = files.place(&format!("{path}.meta"));
    let mut meta = match fs::read(&file) {
        Ok(bytes) => {
            AssetMeta::<ImageLoader, ()>::deserialize(&bytes).map_err(|error| error.to_string())?
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            AssetMeta::new(AssetAction::Load {
                loader: image_loader.to_owned(),
                settings: ImageLoaderSettings::default(),
            })
        }
        Err(error) => return Err(error.to_string()),
    };
    let AssetAction::Load { loader, settings } = &mut meta.asset else {
        return Ok(false);
    };
    if loader != image_loader && loader != "ImageLoader" {
        return Ok(false);
    }
    let is_srgb = wanted.is_srgb.unwrap_or(settings.is_srgb);
    let has_to_repeat = wanted.is_repeated && matches!(settings.sampler, ImageSampler::Default);
    if settings.is_srgb == is_srgb && !has_to_repeat {
        return Ok(false);
    }
    settings.is_srgb = is_srgb;
    if has_to_repeat {
        settings.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
            address_mode_u: ImageAddressMode::Repeat,
            address_mode_v: ImageAddressMode::Repeat,
            ..ImageSamplerDescriptor::linear()
        });
    }
    replace_file(&file, &meta.serialize()).map_err(|error| error.to_string())?;
    Ok(true)
}

/// Writes `content` beside `file` first, so that `file` is never half written. A link stays a link.
fn replace_file(file: &Path, content: &[u8]) -> io::Result<()> {
    let file = file.canonicalize().unwrap_or_else(|_| file.to_owned());
    let mut new = file.clone().into_os_string();
    new.push(".new");
    fs::write(&new, content)?;
    fs::rename(&new, &file).inspect_err(|_| {
        let _ = fs::remove_file(&new);
    })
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

    #[test]
    fn only_an_image_that_says_so_has_occlusion() {
        let asset = |name: &str| {
            let mut entry = FieldEntry::text("", String::new());
            entry.path = name.to_owned();
            entry.value = FieldValue::Asset {
                asset_type: "bevy_image::image::Image".into(),
                path: None,
                value: None,
            };
            entry
        };
        let entries = [
            asset("metallic_roughness_texture"),
            asset("occlusion_texture"),
        ];
        for (image, count) in [
            ("storm_mr.png", 1),
            ("farm_metallicroughness.png", 1),
            ("farm_orm.png", 2),
        ] {
            let set = texture_set(&[image.to_owned()], &entries);
            assert_eq!(set.fields.len(), count, "{image}");
        }
    }
}
