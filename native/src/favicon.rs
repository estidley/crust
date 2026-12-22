//! The icons that are saved with bookmarks.

use crate::canvas::pictures;
use crate::net::Net;
use crate::shelf::ICON;
use base64::prelude::{BASE64_STANDARD, Engine as _};
use blitz_traits::net::{Request, Url};
use std::sync::Arc;

/// Twice the size on the bookmarks bar, for screens with small pixels.
const SIDE: u32 = 32;

/// Loads the icon of a page, as an address with the whole picture in it.
pub async fn load(net: &Arc<Net>, icon: Url, page: Url) -> Option<String> {
    let reply = net.part(Request::get(icon), Some(page), "image").await;
    let body = reply.ok()?.body;
    // A large picture takes a moment, and the window shouldn't wait for it.
    let icon = tokio::task::spawn_blocking(move || pack(&body));
    icon.await.ok()?
}

fn pack(file: &[u8]) -> Option<String> {
    let pixels = pictures::decode_icon(file, SIDE)?;
    let (_, file) = pictures::encode(&pixels, "image/png", 1.0)?;
    Some(format!("{ICON}{}", BASE64_STANDARD.encode(file)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiny_skia::Pixmap;

    #[test]
    fn saved_icons_are_small() {
        let large = Pixmap::new(64, 32).unwrap();
        let (_, picture) = pictures::encode(&large, "image/png", 1.0).unwrap();
        let drawing = "<svg xmlns='http://www.w3.org/2000/svg' width='90000' height='45000'>\
                       <rect width='9' height='9'/></svg>";
        for file in [picture.as_slice(), drawing.as_bytes()] {
            let icon = pack(file).unwrap();
            let file = BASE64_STANDARD.decode(icon.strip_prefix(ICON).unwrap());
            let pixels = pictures::decode(&file.unwrap()).unwrap();
            assert_eq!((pixels.width(), pixels.height()), (32, 16));
        }
        assert_eq!(pack(b"<html>Not found</html>"), None);
    }
}
