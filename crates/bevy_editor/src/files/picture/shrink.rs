use bevy_color::{ColorToPacked, LinearRgba, Srgba};
use bevy_image::Image;
use bevy_math::UVec2;
use image::{
    imageops::{self, FilterType},
    Rgba, Rgba32FImage, RgbaImage,
};

/// The size of a picture in pixels, twice that of a tile.
pub(super) const SIZE: UVec2 = UVec2::new(176, 128);
/// The size that a picture is drawn in before it is cut out.
pub(super) const DRAWN_SIZE: UVec2 = UVec2::new(528, 384);
/// The free pixels on each side.
const MARGIN: u32 = 4;
/// A drawing with fewer pixels cannot be seen in a picture.
const LEAST_DRAWN: usize = 64;

/// Cuts out what is drawn in `drawn` and fits it into a picture. `None` if next to nothing is
/// drawn.
pub(super) fn cut_out(drawn: Image) -> Option<RgbaImage> {
    let drawn = drawn.try_into_dynamic().ok()?.into_rgba8();
    let (mut from, mut to) = (UVec2::MAX, UVec2::ZERO);
    let mut count = 0;
    for (x, y, pixel) in drawn.enumerate_pixels() {
        if pixel.0[3] > 0 {
            count += 1;
            from = from.min(UVec2::new(x, y));
            to = to.max(UVec2::new(x + 1, y + 1));
        }
    }
    if count < LEAST_DRAWN {
        return None;
    }
    let size = to - from;
    let part = Rgba32FImage::from_fn(size.x, size.y, |x, y| {
        let Rgba([r, g, b, a]) = *drawn.get_pixel(from.x + x, from.y + y);
        let color = LinearRgba::from(Srgba::from_u8_array_no_alpha([r, g, b]));
        Rgba([color.red, color.green, color.blue, f32::from(a) / 255.0])
    });
    let room = (SIZE - 2 * MARGIN).as_vec2() / size.as_vec2();
    let fitting = (size.as_vec2() * room.min_element().min(1.0)).round();
    let fitting = fitting.as_uvec2().max(UVec2::ONE);
    let part = imageops::resize(&part, fitting.x, fitting.y, FilterType::Triangle);
    let start = (SIZE - fitting) / 2;
    let mut picture = RgbaImage::new(SIZE.x, SIZE.y);
    for (x, y, pixel) in part.enumerate_pixels() {
        let Rgba([r, g, b, a]) = *pixel;
        if a > 0.0 {
            let color = LinearRgba::new(r / a, g / a, b / a, a);
            let color = Srgba::from(color).to_u8_array();
            picture.put_pixel(start.x + x, start.y + y, Rgba(color));
        }
    }
    Some(picture)
}
