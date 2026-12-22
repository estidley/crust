//! The graphics driver's OpenGL ES, for canvases that pages draw on with WebGL.
//!
//! The driver compiles the shaders of a page as they are. Each canvas has a
//! context of its own, and draws on a picture in the graphics card's memory that
//! is copied to the canvas when a script is done with a frame.

use std::cell::{Cell, RefCell};
use std::ffi::{CStr, c_void};
use std::mem::{size_of, transmute};
use std::ptr::{null, null_mut};

use glow::HasContext;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::{GetDC, HDC, ReleaseDC};
use windows_sys::Win32::Graphics::OpenGL::{
    ChoosePixelFormat, HGLRC, PFD_DOUBLEBUFFER, PFD_DRAW_TO_WINDOW, PFD_SUPPORT_OPENGL,
    PFD_TYPE_RGBA, PIXELFORMATDESCRIPTOR, SetPixelFormat, wglCreateContext, wglDeleteContext,
    wglGetCurrentContext, wglGetProcAddress, wglMakeCurrent,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, WS_POPUP,
};
use windows_sys::w;

type CreateContext = unsafe extern "system" fn(HDC, HGLRC, *const i32) -> HGLRC;

const MAJOR_VERSION: i32 = 0x2091;
const MINOR_VERSION: i32 = 0x2092;
const FLAGS: i32 = 0x2094;
const PROFILE: i32 = 0x9126;
/// Reading past the end of a buffer gives nothing instead of other memory.
const ROBUST_ACCESS: i32 = 4;
const ES_PROFILE: i32 = 4;

/// What a page wants of its canvas.
#[derive(Clone, Copy)]
pub struct Wishes {
    pub alpha: bool,
    pub depth: bool,
    pub stencil: bool,
    pub smooth: bool,
    pub premultiplied: bool,
}

/// Windows expects each thread that has a window to look at the messages for it.
pub fn empty_queue() {
    // SAFETY: a plain loop over this thread's own messages.
    unsafe {
        let mut message = std::mem::zeroed::<MSG>();
        while PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) != 0 {
            DispatchMessageW(&message);
        }
    }
}

/// A window that nobody sees. OpenGL needs one to draw with.
struct Window {
    handle: HWND,
    dc: HDC,
}

impl Window {
    fn new() -> Option<Self> {
        // SAFETY: the class is one of Windows' own, and everything else may be empty.
        unsafe {
            let (class, none) = (w!("STATIC"), null_mut());
            let handle = CreateWindowExW(
                0,
                class,
                null(),
                WS_POPUP,
                0,
                0,
                1,
                1,
                none,
                none,
                none,
                null(),
            );
            if handle.is_null() {
                return None;
            }
            let window = Self {
                handle,
                dc: GetDC(handle),
            };
            let format = PIXELFORMATDESCRIPTOR {
                nSize: size_of::<PIXELFORMATDESCRIPTOR>() as u16,
                nVersion: 1,
                dwFlags: PFD_DRAW_TO_WINDOW | PFD_SUPPORT_OPENGL | PFD_DOUBLEBUFFER,
                iPixelType: PFD_TYPE_RGBA,
                cColorBits: 32,
                ..Default::default()
            };
            let chosen = ChoosePixelFormat(window.dc, &format);
            (chosen != 0 && SetPixelFormat(window.dc, chosen, &format) != 0).then_some(window)
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: both were made by `new`, and nothing uses them any more.
        unsafe {
            ReleaseDC(self.handle, self.dc);
            DestroyWindow(self.handle);
        }
    }
}

/// Finds a function of OpenGL. New ones are in the driver, old ones in Windows.
fn find(name: &CStr) -> *const c_void {
    // SAFETY: the name ends with a zero, and a context is current.
    unsafe {
        let name = name.as_ptr().cast();
        let found = wglGetProcAddress(name).map_or(0, |found| found as usize);
        // Drivers also say "no" with small numbers and with -1.
        if !matches!(found, 0..=3 | usize::MAX) {
            return found as *const c_void;
        }
        let library = GetModuleHandleW(w!("opengl32.dll"));
        GetProcAddress(library, name).map_or(null(), |found| found as *const c_void)
    }
}

/// The pictures that a page draws on when it has not chosen one of its own.
#[derive(Default)]
struct Target {
    drawn: Option<glow::Framebuffer>,
    color: Option<glow::Renderbuffer>,
    depth: Option<glow::Renderbuffer>,
    /// The same without its extra samples.
    plain: Option<glow::Framebuffer>,
    plain_color: Option<glow::Renderbuffer>,
}

/// Which parts of a picture the page lets drawing change: colors, depth and stencil.
pub type Masks = ([bool; 4], bool, u32);

/// What a renderbuffer holds.
#[derive(Clone, Copy)]
pub enum Holds {
    Fractions,
    Whole,
    Natural,
    Depth,
    Stencil,
    Both,
}

/// OpenGL for one canvas.
pub struct Driver {
    pub gl: glow::Context,
    pub wishes: Wishes,
    size: Cell<(u32, u32)>,
    target: RefCell<Target>,
    context: HGLRC,
    window: Window,
}

impl Driver {
    /// Nothing, if the driver has no OpenGL ES that is safe for pages.
    pub fn new(width: u32, height: u32, wishes: Wishes) -> Option<Self> {
        let window = Window::new()?;
        // SAFETY: each context is only used while it's current, and deleted once.
        let (gl, context) = unsafe {
            let before = wglCreateContext(window.dc);
            if before.is_null() || wglMakeCurrent(window.dc, before) == 0 {
                return None;
            }
            let create = find(c"wglCreateContextAttribsARB");
            let mut context = null_mut();
            if !create.is_null() {
                let create = transmute::<*const c_void, CreateContext>(create);
                let wanted = [
                    [MAJOR_VERSION, 3],
                    [MINOR_VERSION, 0],
                    [PROFILE, ES_PROFILE],
                    [FLAGS, ROBUST_ACCESS],
                    [0, 0],
                ];
                context = create(window.dc, null_mut(), wanted.as_ptr().cast());
            }
            wglMakeCurrent(null_mut(), null_mut());
            wglDeleteContext(before);
            if context.is_null() || wglMakeCurrent(window.dc, context) == 0 {
                return None;
            }
            (glow::Context::from_loader_function_cstr(find), context)
        };
        let target = RefCell::default();
        let driver = Self {
            gl,
            wishes,
            size: Cell::default(),
            target,
            context,
            window,
        };
        driver.resize(width, height);
        Some(driver)
    }

    /// Has the next calls go to this canvas.
    pub fn choose(&self) {
        // SAFETY: the context and its window live as long as this does.
        unsafe {
            if wglGetCurrentContext() != self.context {
                wglMakeCurrent(self.window.dc, self.context);
            }
        }
    }

    /// The picture to draw on when the page has not chosen one of its own.
    pub fn own_picture(&self) -> Option<glow::Framebuffer> {
        self.target.borrow().drawn
    }

    pub fn size(&self) -> (u32, u32) {
        self.size.get()
    }

    /// Makes new, empty pictures.
    pub fn resize(&self, width: u32, height: u32) {
        self.choose();
        let gl = &self.gl;
        // The page goes on drawing on its own framebuffer, if it has one bound.
        let own = self.target.borrow().drawn;
        let frames = [
            (glow::DRAW_FRAMEBUFFER, glow::DRAW_FRAMEBUFFER_BINDING),
            (glow::READ_FRAMEBUFFER, glow::READ_FRAMEBUFFER_BINDING),
        ]
        // SAFETY: this only asks.
        .map(|(target, what)| (target, unsafe { gl.get_parameter_framebuffer(what) }))
        .map(|(target, bound)| (target, bound.filter(|_| bound != own)));
        self.forget_pictures();
        // SAFETY: plain calls with names that OpenGL gave out itself.
        unsafe {
            let most = gl.get_parameter_i32(glow::MAX_RENDERBUFFER_SIZE);
            let fit = |length: u32| (length.max(1) as i32).min(most);
            let (across, down) = (fit(width), fit(height));
            self.size.set((across as u32, down as u32));
            let samples = if self.wishes.smooth {
                gl.get_parameter_i32(glow::MAX_SAMPLES).min(4)
            } else {
                0
            };
            let bound = gl.get_parameter_renderbuffer(glow::RENDERBUFFER_BINDING);
            let picture = |format: u32, samples: i32| {
                let made = gl.create_renderbuffer().ok();
                gl.bind_renderbuffer(glow::RENDERBUFFER, made);
                gl.renderbuffer_storage_multisample(
                    glow::RENDERBUFFER,
                    samples,
                    format,
                    across,
                    down,
                );
                made
            };
            let target = &mut *self.target.borrow_mut();
            target.color = picture(glow::RGBA8, samples);
            target.plain_color = picture(glow::RGBA8, 0);
            if self.wishes.depth || self.wishes.stencil {
                target.depth = picture(glow::DEPTH24_STENCIL8, samples);
            }
            gl.bind_renderbuffer(glow::RENDERBUFFER, bound);
            let frame = |color, depth| {
                let made = gl.create_framebuffer().ok();
                gl.bind_framebuffer(glow::FRAMEBUFFER, made);
                let (kind, part) = (glow::FRAMEBUFFER, glow::RENDERBUFFER);
                gl.framebuffer_renderbuffer(kind, glow::COLOR_ATTACHMENT0, part, color);
                if depth {
                    let both = glow::DEPTH_STENCIL_ATTACHMENT;
                    gl.framebuffer_renderbuffer(kind, both, part, target.depth);
                }
                made
            };
            target.plain = frame(target.plain_color, false);
            target.drawn = frame(target.color, target.depth.is_some());
            for (kind, frame) in frames {
                gl.bind_framebuffer(kind, frame.or(target.drawn));
            }
        }
    }

    /// Empties the page's own picture.
    pub fn wipe(&self, masks: Masks) {
        self.clearing(masks, |gl| {
            // SAFETY: plain calls with names that OpenGL gave out itself.
            unsafe {
                gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, self.own_picture());
                gl.clear_buffer_f32_slice(glow::COLOR, 0, &[0.0; 4]);
                if self.wishes.depth || self.wishes.stencil {
                    gl.clear_buffer_depth_stencil(glow::DEPTH_STENCIL, 0, 1.0, 0);
                }
            }
        });
    }

    /// Empties the renderbuffer that is bound, which starts out with whatever was in
    /// that memory before.
    pub fn empty_renderbuffer(&self, masks: Masks, holds: Holds) {
        self.clearing(masks, |gl| {
            // SAFETY: as above. The framebuffer is only there for this.
            unsafe {
                let picture = gl.get_parameter_renderbuffer(glow::RENDERBUFFER_BINDING);
                let frame = gl.create_framebuffer().ok();
                gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, frame);
                let part = match holds {
                    Holds::Depth => glow::DEPTH_ATTACHMENT,
                    Holds::Stencil => glow::STENCIL_ATTACHMENT,
                    Holds::Both => glow::DEPTH_STENCIL_ATTACHMENT,
                    _ => glow::COLOR_ATTACHMENT0,
                };
                let (target, kind) = (glow::DRAW_FRAMEBUFFER, glow::RENDERBUFFER);
                gl.framebuffer_renderbuffer(target, part, kind, picture);
                if gl.check_framebuffer_status(target) == glow::FRAMEBUFFER_COMPLETE {
                    match holds {
                        Holds::Fractions => gl.clear_buffer_f32_slice(glow::COLOR, 0, &[0.0; 4]),
                        Holds::Whole => gl.clear_buffer_i32_slice(glow::COLOR, 0, &[0; 4]),
                        Holds::Natural => gl.clear_buffer_u32_slice(glow::COLOR, 0, &[0; 4]),
                        Holds::Depth => gl.clear_buffer_f32_slice(glow::DEPTH, 0, &[1.0]),
                        Holds::Stencil => gl.clear_buffer_i32_slice(glow::STENCIL, 0, &[0]),
                        Holds::Both => {
                            gl.clear_buffer_depth_stencil(glow::DEPTH_STENCIL, 0, 1.0, 0);
                        }
                    }
                }
                if let Some(frame) = frame {
                    gl.delete_framebuffer(frame);
                }
            }
        });
    }

    /// Lets `work` clear everything, and puts back what the page has set.
    fn clearing(&self, (colors, depth, stencil): Masks, work: impl FnOnce(&glow::Context)) {
        self.choose();
        let gl = &self.gl;
        // SAFETY: plain calls with names that OpenGL gave out itself.
        unsafe {
            let drawn = gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING);
            let switches = [glow::SCISSOR_TEST, glow::RASTERIZER_DISCARD]
                .map(|switch| (switch, gl.is_enabled(switch)));
            switches.iter().for_each(|(switch, _)| gl.disable(*switch));
            gl.color_mask(true, true, true, true);
            gl.depth_mask(true);
            gl.stencil_mask_separate(glow::FRONT, u32::MAX);
            work(gl);
            gl.color_mask(colors[0], colors[1], colors[2], colors[3]);
            gl.depth_mask(depth);
            gl.stencil_mask_separate(glow::FRONT, stencil);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, drawn);
            for (switch, on) in switches {
                if on {
                    gl.enable(switch);
                }
            }
        }
    }

    /// Goes back to the page's own picture before the one it draws on is deleted.
    pub fn leave(&self, name: u32) {
        self.choose();
        let both = [
            (glow::DRAW_FRAMEBUFFER, glow::DRAW_FRAMEBUFFER_BINDING),
            (glow::READ_FRAMEBUFFER, glow::READ_FRAMEBUFFER_BINDING),
        ];
        for (target, binding) in both {
            // SAFETY: plain calls with names that OpenGL gave out itself.
            unsafe {
                let bound = self.gl.get_parameter_framebuffer(binding);
                if bound.is_some_and(|bound| bound.0.get() == name) {
                    self.gl.bind_framebuffer(target, self.own_picture());
                }
            }
        }
    }

    /// Runs `work` with what the page reads from. When that is the page's own
    /// picture, it reads a copy without the extra samples, as drivers can't read
    /// those. `work` learns whether it reads the page's own picture.
    pub fn reading<R>(&self, work: impl FnOnce(&glow::Context, bool) -> R) -> R {
        self.choose();
        let gl = &self.gl;
        let target = self.target.borrow();
        // SAFETY: plain calls with names that OpenGL gave out itself, and everything
        // that a page may have set is put back.
        unsafe {
            let read = gl.get_parameter_framebuffer(glow::READ_FRAMEBUFFER_BINDING);
            if read.is_none() || read != target.drawn {
                return work(gl, false);
            }
            let drawn = gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING);
            let cut = gl.is_enabled(glow::SCISSOR_TEST);
            gl.disable(glow::SCISSOR_TEST);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, target.plain);
            let (width, height) = self.size.get();
            let (across, down) = (width as i32, height as i32);
            let (color, exact) = (glow::COLOR_BUFFER_BIT, glow::NEAREST);
            gl.blit_framebuffer(0, 0, across, down, 0, 0, across, down, color, exact);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, drawn);
            if cut {
                gl.enable(glow::SCISSOR_TEST);
            }
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, target.plain);
            let result = work(gl, true);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, read);
            result
        }
    }

    fn forget_pictures(&self) {
        let target = self.target.take();
        // SAFETY: the names are from `resize`, and forgotten here.
        unsafe {
            for frame in [target.drawn, target.plain].into_iter().flatten() {
                self.gl.delete_framebuffer(frame);
            }
            let pictures = [target.color, target.plain_color, target.depth];
            for picture in pictures.into_iter().flatten() {
                self.gl.delete_renderbuffer(picture);
            }
        }
    }

    /// The picture as canvases have it: from the top, with colors multiplied by
    /// their alpha.
    pub fn pixels(&self) -> Vec<u8> {
        self.choose();
        let gl = &self.gl;
        let (width, height) = self.size.get();
        let target = self.target.borrow();
        let row = width as usize * 4;
        let mut upside_down = vec![0; row * height as usize];
        // SAFETY: the bytes have room for the whole picture, and everything that a page
        // may have set is put back.
        unsafe {
            let drawn = gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING);
            let read = gl.get_parameter_framebuffer(glow::READ_FRAMEBUFFER_BINDING);
            let packed = gl.get_parameter_buffer(glow::PIXEL_PACK_BUFFER_BINDING);
            let layout = [
                glow::PACK_ALIGNMENT,
                glow::PACK_ROW_LENGTH,
                glow::PACK_SKIP_PIXELS,
                glow::PACK_SKIP_ROWS,
            ]
            .map(|name| (name, gl.get_parameter_i32(name)));
            let cut = gl.is_enabled(glow::SCISSOR_TEST);

            gl.disable(glow::SCISSOR_TEST);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, target.drawn);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, target.plain);
            let (across, down) = (width as i32, height as i32);
            let (color, exact) = (glow::COLOR_BUFFER_BIT, glow::NEAREST);
            gl.blit_framebuffer(0, 0, across, down, 0, 0, across, down, color, exact);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, target.plain);
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
            for (name, _) in layout {
                gl.pixel_store_i32(name, i32::from(name == glow::PACK_ALIGNMENT));
            }
            let bytes = glow::PixelPackData::Slice(Some(&mut upside_down));
            gl.read_pixels(0, 0, across, down, glow::RGBA, glow::UNSIGNED_BYTE, bytes);

            for (name, value) in layout {
                gl.pixel_store_i32(name, value);
            }
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, packed);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, drawn);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, read);
            if cut {
                gl.enable(glow::SCISSOR_TEST);
            }
        }
        let mut pixels = Vec::with_capacity(upside_down.len());
        for line in upside_down.chunks_exact(row).rev() {
            pixels.extend_from_slice(line);
        }
        let (parts, _) = pixels.as_chunks_mut::<4>();
        if !self.wishes.alpha {
            parts.iter_mut().for_each(|pixel| pixel[3] = 255);
        } else if !self.wishes.premultiplied {
            for pixel in parts {
                let alpha = u32::from(pixel[3]);
                for part in &mut pixel[..3] {
                    *part = ((u32::from(*part) * alpha + 127) / 255) as u8;
                }
            }
        } else {
            // A page can write colors that are brighter than their alpha allows.
            for pixel in parts {
                let alpha = pixel[3];
                pixel[..3]
                    .iter_mut()
                    .for_each(|part| *part = (*part).min(alpha));
            }
        }
        pixels
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        self.choose();
        self.forget_pictures();
        // SAFETY: nothing uses the context after this.
        unsafe {
            wglMakeCurrent(null_mut(), null_mut());
            wglDeleteContext(self.context);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WISHES: Wishes = Wishes {
        alpha: true,
        depth: true,
        stencil: false,
        smooth: true,
        premultiplied: true,
    };

    #[test]
    fn the_driver_draws_and_the_top_comes_first() {
        // Computers without a graphics driver have nothing to test.
        let Some(driver) = Driver::new(4, 3, WISHES) else {
            return;
        };
        let gl = &driver.gl;
        // SAFETY: plain calls to the context that was just made.
        let version = unsafe {
            gl.clear_color(0.0, 0.0, 1.0, 1.0);
            gl.clear(glow::COLOR_BUFFER_BIT);
            gl.enable(glow::SCISSOR_TEST);
            gl.scissor(0, 2, 4, 1);
            gl.clear_color(1.0, 0.0, 0.0, 1.0);
            gl.clear(glow::COLOR_BUFFER_BIT);
            assert_eq!(gl.get_error(), glow::NO_ERROR);
            gl.get_parameter_string(glow::VERSION)
        };
        assert!(version.starts_with("OpenGL ES 3"), "{version}");
        let pixels = driver.pixels();
        assert_eq!(pixels[..4], [255, 0, 0, 255]);
        assert_eq!(pixels[pixels.len() - 4..], [0, 0, 255, 255]);
    }

    #[test]
    fn the_driver_reads_both_kinds_of_shaders() {
        let Some(driver) = Driver::new(1, 1, WISHES) else {
            return;
        };
        let old = "precision mediump float; varying vec2 a; uniform sampler2D b; \
                   void main() { gl_FragColor = texture2D(b, a); }";
        let new = "#version 300 es\nprecision highp float; in vec2 a; out vec4 c; \
                   void main() { c = vec4(a, dFdx(a)); }";
        for (text, good) in [
            (old, true),
            (new, true),
            ("void main() { nonsense }", false),
        ] {
            // SAFETY: plain calls to the context that was just made.
            unsafe {
                let shader = driver.gl.create_shader(glow::FRAGMENT_SHADER).unwrap();
                driver.gl.shader_source(shader, text);
                driver.gl.compile_shader(shader);
                assert_eq!(driver.gl.get_shader_compile_status(shader), good, "{text}");
            }
        }
    }
}
