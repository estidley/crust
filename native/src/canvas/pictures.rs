//! Pictures for canvases: which ones a page has, and whether it may read them.

use super::sheet::{Picture, Pixels};
use blitz_dom::BaseDocument;
use blitz_dom::node::ImageData;
use image::imageops::{self, FilterType};
use image::{ImageReader, Limits, RgbaImage};
use std::collections::HashMap;
use std::io::Cursor;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use tiny_skia::{ColorU8, IntSize, Pixmap, Transform};

/// The most memory a single picture may take.
const MOST_BYTES: u64 = 512 << 20;

type Found = HashMap<String, Loose>;

static ALBUMS: LazyLock<Mutex<HashMap<u64, Found>>> = LazyLock::new(Mutex::default);
static LAST: AtomicU64 = AtomicU64::new(0);

/// What is known about the picture at an address.
pub struct Loose {
    /// The file, if the picture isn't on the page itself.
    pub body: Option<Arc<[u8]>>,
    /// It comes from the page's own site.
    pub own: bool,
    /// Its site lets scripts on this page read it.
    pub open: bool,
}

/// The pictures of one page. They're gone when the page is.
pub struct Album(pub u64);

impl Album {
    pub fn new() -> Self {
        Self(LAST.fetch_add(1, Ordering::Relaxed) + 1)
    }
}

impl Drop for Album {
    fn drop(&mut self) {
        albums().remove(&self.0);
    }
}

fn albums() -> MutexGuard<'static, HashMap<u64, Found>> {
    ALBUMS.lock().expect("no panics while held")
}

pub fn keep(album: u64, address: &str, picture: Loose) {
    albums()
        .entry(album)
        .or_default()
        .insert(address.to_owned(), picture);
}

/// The picture in an element, or the one that a script loaded without showing it. `asks` is
/// whether the page asked the other site for permission to read it.
pub fn find(
    album: u64,
    address: &str,
    asks: bool,
    document: &BaseDocument,
    node: Option<blitz_dom::NodeId>,
) -> Option<Picture> {
    let (body, clean) = {
        let albums = albums();
        let known = albums.get(&album).and_then(|found| found.get(address));
        let clean = known.is_some_and(|known| known.own || known.open && asks);
        (known.and_then(|known| known.body.clone()), clean)
    };
    let element = node.and_then(|node| document.get_node(node)?.element_data());
    let shown = element.and_then(|element| match element.image_data()? {
        ImageData::Raster(shown) => {
            premultiplied(shown.pixels()?.data(), shown.width, shown.height)
        }
        ImageData::Svg(_) => render(element.svg_data()?),
        ImageData::None => None,
    });
    let pixels = shown.or_else(|| decode(&body?))?;
    let pixels = Arc::new(Pixels(pixels));
    Some(Picture { pixels, clean })
}

/// Red, green, blue and alpha as the painter wants them.
pub fn premultiplied(data: &[u8], width: u32, height: u32) -> Option<Pixmap> {
    let mut data = data.to_vec();
    for pixel in data.as_chunks_mut::<4>().0 {
        let [red, green, blue, alpha] = *pixel;
        if alpha < 255 {
            let color = ColorU8::from_rgba(red, green, blue, alpha).premultiply();
            *pixel = [color.red(), color.green(), color.blue(), alpha];
        }
    }
    Pixmap::from_vec(data, IntSize::from_wh(width, height)?)
}

/// Reads a picture file.
pub fn decode(file: &[u8]) -> Option<Pixmap> {
    let mut reader = ImageReader::new(Cursor::new(file))
        .with_guessed_format()
        .ok()?;
    if reader.format().is_none() {
        return render(&drawing(file)?);
    }
    let mut limits = Limits::default();
    limits.max_alloc = Some(MOST_BYTES);
    reader.limits(limits);
    let picture = reader.decode().ok()?.into_rgba8();
    let (width, height) = picture.dimensions();
    premultiplied(picture.as_raw(), width, height)
}

/// Reads a picture that is made of shapes.
fn drawing(file: &[u8]) -> Option<usvg::Tree> {
    // A drawing can name other pictures. Without this, they could come from the user's disk.
    let image_href = usvg::ImageHrefResolver {
        resolve_string: Box::new(|_, _, _| None),
        ..usvg::ImageHrefResolver::default()
    };
    let sources = usvg::Resolvers {
        image_href,
        ..usvg::Resolvers::default()
    };
    usvg::Tree::from_data(file, &usvg::Options::default(), &sources).ok()
}

/// Reads a picture file as an icon of at most `side` by `side` pixels.
pub fn decode_icon(file: &[u8], side: u32) -> Option<Pixmap> {
    let fit = |width: f32, height: f32| {
        let scale = side as f32 / width.max(height);
        let pixels = |length: f32| (length * scale).round().max(1.0) as u32;
        Some((scale, IntSize::from_wh(pixels(width), pixels(height))?))
    };
    if image::guess_format(file).is_err() {
        // Drawn at this size it stays sharp, and it can't ask for a huge amount of memory.
        let tree = drawing(file)?;
        let (scale, size) = fit(tree.size().width(), tree.size().height())?;
        let mut pixels = Pixmap::new(size.width(), size.height())?;
        let transform = Transform::from_scale(scale, scale);
        resvg::render(&tree, transform, &mut pixels.as_mut());
        return Some(pixels);
    }
    let pixels = decode(file)?;
    let (width, height) = (pixels.width(), pixels.height());
    if width.max(height) <= side {
        return Some(pixels);
    }
    let (_, size) = fit(width as f32, height as f32)?;
    let large = RgbaImage::from_raw(width, height, pixels.take())?;
    let small = imageops::resize(&large, size.width(), size.height(), FilterType::Triangle);
    Pixmap::from_vec(small.into_raw(), size)
}

/// The size of a drawing when nothing else says how large it should be.
pub fn size_of_drawing(file: &[u8]) -> Option<(u32, u32)> {
    let text = std::str::from_utf8(file).ok()?;
    let options = usvg::roxmltree::ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    let document = usvg::roxmltree::Document::parse_with_options(text, options).ok()?;
    let root = document.root_element();
    let side = |name| {
        let text = root.attribute(name)?;
        let number = text.trim_end_matches("px").trim().parse::<f64>().ok()?;
        (number > 0.0).then_some(number)
    };
    let numbers = root.attribute("viewBox").unwrap_or_default();
    let numbers = numbers
        .split([' ', ','])
        .filter_map(|number| number.parse::<f64>().ok());
    let ratio = match numbers.collect::<Vec<_>>()[..] {
        [_, _, width, height] if width > 0.0 && height > 0.0 => Some(width / height),
        _ => None,
    };
    let (width, height) = match (side("width"), side("height"), ratio) {
        (Some(width), Some(height), _) => (width, height),
        (Some(width), None, Some(ratio)) => (width, width / ratio),
        (None, Some(height), Some(ratio)) => (height * ratio, height),
        (None, None, Some(ratio)) => (300_f64.min(150.0 * ratio), 150_f64.min(300.0 / ratio)),
        (width, height, None) => (width.unwrap_or(300.0), height.unwrap_or(150.0)),
    };
    Some((
        width.round().max(1.0) as u32,
        height.round().max(1.0) as u32,
    ))
}

/// Draws a picture that is made of shapes.
fn render(tree: &usvg::Tree) -> Option<Pixmap> {
    let size = tree.size().to_int_size();
    let mut pixels = Pixmap::new(size.width(), size.height())?;
    resvg::render(tree, Transform::identity(), &mut pixels.as_mut());
    Some(pixels)
}

/// Writes pixels as a file. Returns its kind, because browsers fall back to PNG.
pub fn encode(pixels: &Pixmap, kind: &str, quality: f64) -> Option<(&'static str, Vec<u8>)> {
    use image::codecs::jpeg::JpegEncoder;
    use image::codecs::png::PngEncoder;
    use image::codecs::webp::WebPEncoder;
    use image::{ExtendedColorType, ImageEncoder};
    let (width, height) = (pixels.width(), pixels.height());
    let mut file = Vec::new();
    let colors = pixels.pixels().iter().map(|pixel| pixel.demultiply());
    if kind == "image/jpeg" {
        // There's no transparency in these. It turns black.
        let solid = pixels.pixels().iter();
        let data: Vec<_> = solid
            .flat_map(|one| [one.red(), one.green(), one.blue()])
            .collect();
        let quality = if (0.0..=1.0).contains(&quality) {
            quality
        } else {
            0.92
        };
        let quality = (quality * 100.0).round().max(1.0) as u8;
        let encoder = JpegEncoder::new_with_quality(&mut file, quality);
        encoder
            .write_image(&data, width, height, ExtendedColorType::Rgb8)
            .ok()?;
        return Some(("image/jpeg", file));
    }
    let data: Vec<_> = colors
        .flat_map(|one| [one.red(), one.green(), one.blue(), one.alpha()])
        .collect();
    if kind == "image/webp" {
        let encoder = WebPEncoder::new_lossless(&mut file);
        encoder
            .write_image(&data, width, height, ExtendedColorType::Rgba8)
            .ok()?;
        return Some(("image/webp", file));
    }
    let encoder = PngEncoder::new(&mut file);
    encoder
        .write_image(&data, width, height, ExtendedColorType::Rgba8)
        .ok()?;
    Some(("image/png", file))
}

impl Picture {
    pub fn new(pixels: Pixmap, clean: bool) -> Rc<Self> {
        let pixels = Arc::new(Pixels(pixels));
        Rc::new(Self { pixels, clean })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_survive_the_round_trip() {
        let pixels = premultiplied(&[255, 0, 0, 255, 0, 0, 255, 128], 2, 1).expect("two pixels");
        for kind in ["image/png", "image/webp"] {
            let (same, file) = encode(&pixels, kind, 1.0).expect("a file");
            assert_eq!(same, kind);
            assert_eq!(decode(&file).expect("a picture").data(), pixels.data());
        }
        assert_eq!(
            encode(&pixels, "image/tiff", 1.0).expect("a file").0,
            "image/png"
        );
        assert!(decode(b"not a picture").is_none());
    }

    #[test]
    fn drawings_have_a_size() {
        for (attributes, size) in [
            ("width='20' height='10px'", (20, 10)),
            ("viewBox='0 0 10 10'", (150, 150)),
            ("viewBox='0,0,40,10' width='20'", (20, 5)),
            ("width='100%'", (300, 150)),
        ] {
            let file = format!("<svg xmlns='http://www.w3.org/2000/svg' {attributes}/>");
            assert_eq!(size_of_drawing(file.as_bytes()), Some(size));
        }
        assert!(size_of_drawing(b"no drawing").is_none());
    }

    #[test]
    fn pictures_of_other_sites_stay_unreadable() {
        let document = BaseDocument::new(blitz_dom::DocumentConfig::default());
        let file = encode(&Pixmap::new(1, 1).expect("a pixel"), "image/png", 1.0);
        let body: Option<Arc<[u8]>> = file.map(|(_, file)| file.into());
        let album = Album::new();
        for (own, open, asks, clean) in [
            (false, false, true, false),
            (false, true, false, false),
            (false, true, true, true),
            (true, false, false, true),
        ] {
            let body = body.clone();
            keep(album.0, "a", Loose { body, own, open });
            let found = find(album.0, "a", asks, &document, None);
            assert_eq!(found.expect("it is there").clean, clean);
        }
        let number = album.0;
        drop(album);
        assert!(find(number, "a", true, &document, None).is_none());
    }
}
