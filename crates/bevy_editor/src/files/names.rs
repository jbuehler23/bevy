//! Fitting the names of files into tiles.

use alloc::{
    format,
    string::{String, ToString},
};

const LINES: usize = 2;

/// The name of a file on the lines of a tile that is `width` logical pixels wide, in the small font.
///
/// Lines break after a separator in the name or before its extension. The end of a name that does
/// not fit is left out, and its extension stays.
pub(super) fn tile_name(name: &str, width: f32) -> String {
    if let Some(text) = on_lines(name, width) {
        return text;
    }
    let start = name.rfind('.').filter(|start| *start > 0);
    let (stem, extension) = name.split_at(start.unwrap_or(name.len()));
    let mut ends = stem.char_indices().rev().map(|(end, _)| end);
    ends.find_map(|end| on_lines(&format!("{}\u{2026}{extension}", &stem[..end]), width))
        .unwrap_or_else(|| name.to_string())
}

/// `name` with a break where a line ends, or `None` if it needs more lines.
fn on_lines(name: &str, width: f32) -> Option<String> {
    let extension = name.rfind('.').filter(|start| *start > 0);
    let mut text = String::new();
    let mut lines = 1;
    let mut used = 0.0;
    let mut start = 0;
    for (index, letter) in name.char_indices() {
        let next = index + letter.len_utf8();
        let is_end = next == name.len()
            || matches!(letter, '_' | '-' | ' ')
            || extension.is_some_and(|extension| extension == next);
        if !is_end {
            continue;
        }
        let part = &name[start..next];
        start = next;
        let needed: f32 = part.chars().map(letter_width).sum();
        if used > 0.0 && used + needed > width {
            text.push('\n');
            lines += 1;
            used = 0.0;
        }
        if needed > width || lines > LINES {
            return None;
        }
        used += needed;
        text.push_str(part);
    }
    Some(text)
}

/// About how wide a letter is in the small font.
fn letter_width(letter: char) -> f32 {
    match letter {
        '.' | 'i' | 'j' | 'l' | 'I' | ' ' | '|' | '(' | ')' => 3.8,
        'f' | 'r' | 't' | '-' | '_' => 5.2,
        'm' | 'w' | 'M' | 'W' | '\u{2026}' => 11.0,
        letter if letter.is_uppercase() => 7.8,
        letter if letter.is_ascii() => 6.8,
        _ => 12.0,
    }
}

#[cfg(test)]
mod tests {
    use super::tile_name;

    const WIDTH: f32 = 88.0;

    #[test]
    fn long_names_break_before_the_extension_or_after_a_separator() {
        assert_eq!(tile_name("Cargo.toml", WIDTH), "Cargo.toml");
        assert_eq!(
            tile_name("rust-toolchain.toml", WIDTH),
            "rust-toolchain\n.toml"
        );
        assert_eq!(
            tile_name("configuration.toml", WIDTH),
            "configuration\n.toml"
        );
        assert_eq!(tile_name("hedge_corner_tall", WIDTH), "hedge_corner_\ntall");
        assert_eq!(tile_name(".gitignore", WIDTH), ".gitignore");
    }

    #[test]
    fn names_that_do_not_fit_lose_the_end_and_keep_the_extension() {
        let name = tile_name("a_very_long_name_of_something_in_a_garden.gltf", WIDTH);
        assert!(name.ends_with("\u{2026}.gltf"), "{name}");
        assert!(name.lines().count() <= 2, "{name}");
        let name = tile_name("Averyveryverylongnameinoneword.png", WIDTH);
        assert!(name.starts_with("Avery"), "{name}");
        assert!(name.replace('\n', "").ends_with("\u{2026}.png"), "{name}");
    }

    #[test]
    fn letters_of_several_bytes_are_kept_whole() {
        let long = "\u{e4}\u{f6}\u{fc}".repeat(20);
        assert!(tile_name(&long, WIDTH).ends_with('\u{2026}'));
    }
}
