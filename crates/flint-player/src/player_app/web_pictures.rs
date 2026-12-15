//! Pictures the player keeps, in a browser (#2351): the web's
//! `save_screenshot(name)` and F12. The picture arrives as a download,
//! `skein.png`, the size of the canvas.
//!
//! # How
//!
//! The copy is the desktop's (`frame_grab.rs`, #2349): the frame copies the
//! surface into a staging buffer in its own encoder, before the HUD pass for
//! `ui: false` and after it otherwise, asks for the buffer's map after its
//! one submission and never waits. A later frame finds the map done and
//! hands the bytes to the browser, which does the rest away from the frame:
//!
//! 1. A `VideoFrame` over the mapped bytes (`BufferView::as_uint8array`,
//!    so they never enter the wasm heap), `BGRX` or `RGBX` with the copy's
//!    padded row as its stride. The browser takes the swizzle, the row
//!    padding and the alpha (the X: opaque) from that description, so no
//!    loop over the pixels runs here. The constructor copies the bytes,
//!    and the buffer is unmapped and dropped at once.
//! 2. `createImageBitmap` of it, then an `OffscreenCanvas`'s
//!    `bitmaprenderer` context takes the bitmap without a copy, and
//!    `convertToBlob({ type: "image/png" })` encodes the PNG: a promise,
//!    which browsers settle off the main thread. That is the worker the
//!    issue asked for if the encode cost a frame, and it never touches one.
//! 3. The blob is offered as a download (`web_page::download_blob`), and
//!    scripts hear `screenshot_saved` with `path` the file's name, the frame
//!    after the promise settles.
//!
//! A name is never written over on the desktop (`skein-2.png`); in a
//! browser the downloads folder is the browser's, and it numbers a second
//! `skein.png` itself.
//!
//! # What can fail
//!
//! A surface without `COPY_SRC`, a format other than 8-bit RGBA or BGRA,
//! a read-back that fails, a browser without `VideoFrame` (WebCodecs) or
//! `OffscreenCanvas`, an encode that refuses: each is `screenshot_failed`
//! with why. A download the browser then blocks (a "this site wants to
//! download several files" prompt, a sandboxed frame without
//! `allow-downloads`) says nothing to the page, so it can't be told apart
//! from one saved.

use super::pictures::{PictureDone, Saved};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

/// Copies on their way back at once; past that an ask waits a frame.
pub const IN_FLIGHT: usize = 4;

/// One picture asked for, waiting for a frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebAsk {
    /// The download's name without `.png`.
    pub stem: String,
    /// What the script asked for, for its event.
    pub name: String,
    /// The HUD and UI documents in.
    pub ui: bool,
}

/// A frame's copy on its way back.
struct InFlight {
    buffer: wgpu::Buffer,
    width: u32,
    height: u32,
    padded_row: u32,
    bgra: bool,
    /// 0 waiting, 1 mapped, 2 failed; set by the map's callback
    mapped: Arc<AtomicU8>,
    /// Whether the map has been asked for (after the submission)
    asked: bool,
    /// The pictures of this copy: (stem, name)
    pictures: Vec<(String, String)>,
}

/// The web player's pictures: the asks waiting, the copies on their way
/// back, and what the browser finished.
#[derive(Default)]
pub struct WebPictures {
    asks: Vec<WebAsk>,
    in_flight: VecDeque<InFlight>,
    /// Pictures the browser finished (or refused), for the next frame's
    /// events. Shared with the encode's promise.
    done: Rc<RefCell<Vec<PictureDone>>>,
}

/// Why nothing can be copied from a canvas whose surface isn't `COPY_SRC`.
const SURFACE_NOT_COPYABLE: &str =
    "the canvas's surface can't be copied in this browser (no COPY_SRC)";

impl WebPictures {
    /// A picture taken from the next frame.
    pub fn ask(&mut self, ask: WebAsk) {
        self.asks.push(ask);
    }

    /// Whether anything waits for a frame or on the GPU: with nothing, the
    /// frame skips every call.
    pub fn idle(&self) -> bool {
        self.asks.is_empty() && self.in_flight.is_empty()
    }

    /// The pictures finished or refused since the last call.
    pub fn take_done(&mut self) -> Vec<PictureDone> {
        std::mem::take(&mut *self.done.borrow_mut())
    }

    /// Before the HUD pass: copy the frame for each picture asked for with
    /// `ui: false`, as the scene left it.
    pub fn before_hud(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        texture: &wgpu::Texture,
        copyable: bool,
    ) {
        self.copy(device, encoder, texture, copyable, false);
    }

    /// After the HUD pass, before the frame's one submission: copy the
    /// frame as shown for each picture asked for with the HUD in.
    pub fn before_submit(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        texture: &wgpu::Texture,
        copyable: bool,
    ) {
        self.copy(device, encoder, texture, copyable, true);
    }

    fn copy(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        texture: &wgpu::Texture,
        copyable: bool,
        ui: bool,
    ) {
        if !self.asks.iter().any(|a| a.ui == ui) {
            return;
        }
        if !copyable {
            self.refuse_asks(ui, SURFACE_NOT_COPYABLE);
            return;
        }
        let bgra = match texture.format() {
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb => true,
            wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Rgba8UnormSrgb => false,
            other => {
                let why =
                    format!("the canvas is {other:?}, and a picture reads 8-bit RGBA or BGRA");
                self.refuse_asks(ui, &why);
                return;
            }
        };
        if self.in_flight.len() >= IN_FLIGHT {
            // Every copy is out: the asks wait for the next frame
            return;
        }
        let (taken, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.asks)
            .into_iter()
            .partition(|a| a.ui == ui);
        self.asks = kept;
        let (width, height) = (texture.width(), texture.height());
        let padded_row = (width * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
            * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Picture Staging"),
            size: u64::from(padded_row) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_row),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        self.in_flight.push_back(InFlight {
            buffer,
            width,
            height,
            padded_row,
            bgra,
            mapped: Arc::new(AtomicU8::new(0)),
            asked: false,
            pictures: taken.into_iter().map(|a| (a.stem, a.name)).collect(),
        });
    }

    fn refuse_asks(&mut self, ui: bool, why: &str) {
        let (refused, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.asks)
            .into_iter()
            .partition(|a| a.ui == ui);
        self.asks = kept;
        self.done
            .borrow_mut()
            .extend(refused.into_iter().map(|a| PictureDone {
                name: a.name,
                result: Err(why.to_string()),
            }));
    }

    /// After the submission: ask for the new copies' maps. WebGPU settles
    /// each with a promise, so nothing here waits or polls.
    pub fn submitted(&mut self) {
        for copy in self.in_flight.iter_mut().filter(|c| !c.asked) {
            copy.asked = true;
            let mapped = copy.mapped.clone();
            copy.buffer
                .slice(..)
                .map_async(wgpu::MapMode::Read, move |result| {
                    mapped.store(if result.is_ok() { 1 } else { 2 }, Ordering::Release);
                });
        }
    }

    /// Each frame: hand every copy that's back to the browser, oldest
    /// first.
    pub fn hand_over_ready(&mut self) {
        while let Some(front) = self.in_flight.front() {
            let state = front.mapped.load(Ordering::Acquire);
            if state == 0 {
                break;
            }
            let copy = self.in_flight.pop_front().expect("the front");
            let made = if state == 1 {
                video_frame(&copy)
            } else {
                Err("the frame's read-back failed".into())
            };
            if state == 1 {
                copy.buffer.unmap();
            }
            match made {
                Ok(frame) => encode_and_offer(
                    frame,
                    copy.width,
                    copy.height,
                    copy.pictures,
                    self.done.clone(),
                ),
                Err(why) => {
                    tracing::warn!(target: "player", "[picture] {why}");
                    self.done
                        .borrow_mut()
                        .extend(copy.pictures.into_iter().map(|(_, name)| PictureDone {
                            name,
                            result: Err(why.clone()),
                        }));
                }
            }
        }
    }
}

#[wasm_bindgen]
extern "C" {
    /// WebCodecs' `VideoFrame`: web-sys has it only behind
    /// `web_sys_unstable_apis`, so the two calls used are bound here.
    #[wasm_bindgen(js_name = VideoFrame)]
    type JsVideoFrame;

    #[wasm_bindgen(constructor, js_class = "VideoFrame", catch)]
    fn new(data: &js_sys::Uint8Array, init: &js_sys::Object) -> Result<JsVideoFrame, JsValue>;

    #[wasm_bindgen(method, js_class = "VideoFrame")]
    fn close(this: &JsVideoFrame);

    /// The global `createImageBitmap`, over a `VideoFrame`.
    #[wasm_bindgen(js_name = createImageBitmap, catch)]
    fn create_image_bitmap(source: &JsVideoFrame) -> Result<js_sys::Promise, JsValue>;
}

/// A `VideoFrame` of the mapped copy: the browser reads the stride, the
/// order and the opacity from the description.
fn video_frame(copy: &InFlight) -> Result<JsVideoFrame, String> {
    let view = copy
        .buffer
        .slice(..)
        .get_mapped_range()
        .map_err(|e| format!("the frame's read-back: {e}"))?;
    let bytes = view.as_uint8array();
    let layout = js_sys::Object::new();
    set(&layout, "offset", 0.into())?;
    set(&layout, "stride", copy.padded_row.into())?;
    let init = js_sys::Object::new();
    set(
        &init,
        "format",
        if copy.bgra { "BGRX" } else { "RGBX" }.into(),
    )?;
    set(&init, "codedWidth", copy.width.into())?;
    set(&init, "codedHeight", copy.height.into())?;
    set(&init, "timestamp", 0.into())?;
    set(&init, "layout", js_sys::Array::of1(&layout).into())?;
    JsVideoFrame::new(bytes, &init).map_err(|e| {
        format!(
            "this browser can't make a picture of the frame (WebCodecs' VideoFrame): {}",
            js_error(&e)
        )
    })
}

fn set(object: &js_sys::Object, key: &str, value: JsValue) -> Result<(), String> {
    js_sys::Reflect::set(object, &key.into(), &value)
        .map(|_| ())
        .map_err(|e| format!("setting {key}: {}", js_error(&e)))
}

fn js_error(e: &JsValue) -> String {
    e.dyn_ref::<js_sys::Error>()
        .map(|e| String::from(e.message()))
        .or_else(|| e.as_string())
        .unwrap_or_else(|| format!("{e:?}"))
}

/// The browser's share, after the frame: a bitmap of `frame`, a PNG of it
/// from an `OffscreenCanvas`, and a download for each picture.
fn encode_and_offer(
    frame: JsVideoFrame,
    width: u32,
    height: u32,
    pictures: Vec<(String, String)>,
    done: Rc<RefCell<Vec<PictureDone>>>,
) {
    wasm_bindgen_futures::spawn_local(async move {
        let png = encode_png(&frame, width, height).await;
        frame.close();
        let mut done = done.borrow_mut();
        for (stem, name) in pictures {
            let file = format!("{stem}.png");
            let result = png
                .as_ref()
                .map_err(Clone::clone)
                .and_then(|blob| super::web_page::download_blob(&file, blob))
                .map(|()| Saved {
                    path: PathBuf::from(&file),
                    uri: None,
                    width,
                    height,
                });
            done.push(PictureDone { name, result });
        }
    });
}

async fn encode_png(
    frame: &JsVideoFrame,
    width: u32,
    height: u32,
) -> Result<web_sys::Blob, String> {
    use wasm_bindgen_futures::JsFuture;
    let bitmap: web_sys::ImageBitmap = JsFuture::from(
        create_image_bitmap(frame)
            .map_err(|e| format!("a bitmap of the frame: {}", js_error(&e)))?,
    )
    .await
    .map_err(|e| format!("a bitmap of the frame: {}", js_error(&e)))?
    .unchecked_into();
    let canvas = web_sys::OffscreenCanvas::new(width, height)
        .map_err(|e| format!("an OffscreenCanvas: {}", js_error(&e)))?;
    let context: web_sys::ImageBitmapRenderingContext = canvas
        .get_context("bitmaprenderer")
        .map_err(|e| format!("a bitmaprenderer context: {}", js_error(&e)))?
        .ok_or("this browser has no bitmaprenderer context")?
        .unchecked_into();
    context.transfer_from_image_bitmap(&bitmap);
    let options = web_sys::ImageEncodeOptions::new();
    options.set_type("image/png");
    let blob = JsFuture::from(
        canvas
            .convert_to_blob_with_options(&options)
            .map_err(|e| format!("the picture's PNG: {}", js_error(&e)))?,
    )
    .await
    .map_err(|e| format!("the picture's PNG: {}", js_error(&e)))?;
    Ok(blob.unchecked_into())
}

impl super::PlayerApp {
    /// The pictures the browser finished, as events for scripts'
    /// `on_event` next frame.
    pub(super) fn hear_web_pictures(&mut self) {
        if self.web_pictures.idle() && self.web_pictures.done.borrow().is_empty() {
            return;
        }
        {
            flint_core::scope!("picture_handover");
            self.web_pictures.hand_over_ready();
        }
        for done in self.web_pictures.take_done() {
            self.hear_picture(done);
        }
    }
}
