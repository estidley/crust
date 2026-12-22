//! Pictures made of pixels. Only the file is kept. The pixels, which often need 20 times as much
//! memory, are there while the picture is on the screen.

use blitz_traits::net::Bytes;
use linebender_resource_handle::Blob;
use std::{
    cell::{Cell, RefCell},
    io::Cursor,
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
    time::{Duration, Instant},
};

/// How long pixels are kept after the picture was last painted, so that scrolling back is fast.
const KEPT: Duration = Duration::from_secs(2);

// Each thread paints its own documents.
thread_local! {
    /// The number of times anything was painted.
    static FRAME: Cell<u64> = const { Cell::new(0) };
    /// The pictures that have pixels at the moment.
    static DECODED: RefCell<Vec<Weak<Mutex<Pixels>>>> = const { RefCell::new(Vec::new()) };
}

#[derive(Debug)]
enum Pixels {
    /// They are made from the file when somebody asks for them.
    Waiting,
    Ready {
        data: Blob<u8>,
        /// The last frame that had the picture.
        frame: u64,
        /// When the picture was first missing from a frame.
        unused: Option<Instant>,
    },
    Broken,
}

#[derive(Debug, Clone)]
pub struct RasterImageData {
    /// The width of the image
    pub width: u32,
    /// The height of the image
    pub height: u32,
    file: Bytes,
    pixels: Arc<Mutex<Pixels>>,
}

impl PartialEq for RasterImageData {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.pixels, &other.pixels)
    }
}

impl RasterImageData {
    /// Reads the size of a picture.
    pub fn new(file: Bytes) -> Result<Self, image::ImageError> {
        let (width, height) = image::ImageReader::new(Cursor::new(&file))
            .with_guessed_format()?
            .into_dimensions()?;
        Ok(Self {
            width,
            height,
            file,
            pixels: Arc::new(Mutex::new(Pixels::Waiting)),
        })
    }

    /// The pixels in RGBA8 format, or nothing if the file is damaged.
    pub fn pixels(&self) -> Option<Blob<u8>> {
        let now = FRAME.get();
        let mut pixels = lock(&self.pixels);
        if let Pixels::Waiting = *pixels {
            *pixels = match self.decode() {
                Some(data) => Pixels::Ready {
                    data: Blob::new(Arc::new(data)),
                    frame: now,
                    unused: None,
                },
                None => Pixels::Broken,
            };
            DECODED.with_borrow_mut(|all| all.push(Arc::downgrade(&self.pixels)));
        }
        match &mut *pixels {
            Pixels::Ready {
                data,
                frame,
                unused,
            } => {
                (*frame, *unused) = (now, None);
                Some(data.clone())
            }
            Pixels::Waiting | Pixels::Broken => None,
        }
    }

    fn decode(&self) -> Option<Vec<u8>> {
        let image = image::ImageReader::new(Cursor::new(&self.file))
            .with_guessed_format()
            .ok()?
            .decode()
            .ok()?;
        let fits = (image.width(), image.height()) == (self.width, self.height);
        fits.then(|| image.into_rgba8().into_raw())
    }
}

/// Says that a frame was painted.
pub fn frame_painted() {
    FRAME.set(FRAME.get() + 1);
    forget_unused_pixels();
}

/// Frees the pixels of pictures that haven't been on the screen for a while.
pub fn forget_unused_pixels() {
    let current = FRAME.get();
    let decoded = DECODED.take();
    let mut kept: Vec<_> = decoded
        .into_iter()
        .filter(|picture| {
            let Some(picture) = picture.upgrade() else {
                return false;
            };
            let mut pixels = lock(&picture);
            let Pixels::Ready { frame, unused, .. } = &mut *pixels else {
                return false;
            };
            if *frame + 1 >= current {
                return true;
            }
            let keep = unused.get_or_insert_with(Instant::now).elapsed() < KEPT;
            if !keep {
                *pixels = Pixels::Waiting;
            }
            keep
        })
        .collect();
    DECODED.with_borrow_mut(|all| all.append(&mut kept));
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture() -> RasterImageData {
        let mut file = Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(3, 2, image::Rgba([1, 2, 3, 255]))
            .write_to(&mut file, image::ImageFormat::Png)
            .unwrap();
        RasterImageData::new(file.into_inner().into()).unwrap()
    }

    #[test]
    fn pixels_come_and_go() {
        let picture = picture();
        assert_eq!((picture.width, picture.height), (3, 2));
        assert!(matches!(*lock(&picture.pixels), Pixels::Waiting));
        assert_eq!(picture.pixels().unwrap().data()[..4], [1, 2, 3, 255]);

        frame_painted();
        assert!(matches!(*lock(&picture.pixels), Pixels::Ready { .. }));
        for _ in 0..3 {
            frame_painted();
        }
        assert!(matches!(*lock(&picture.pixels), Pixels::Ready { .. }));
        std::thread::sleep(KEPT);
        forget_unused_pixels();
        assert!(matches!(*lock(&picture.pixels), Pixels::Waiting));
        assert_eq!(picture.pixels().unwrap().data().len(), 24);
    }

    #[test]
    fn damaged_files() {
        assert!(RasterImageData::new(Bytes::from_static(b"nothing")).is_err());
        let picture = picture();
        let cut = RasterImageData::new(picture.file.slice(..picture.file.len() / 2)).unwrap();
        assert!(cut.pixels().is_none());
    }
}
