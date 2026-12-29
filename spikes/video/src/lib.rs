//! Milestone 0, test 3: our .mkv -> WebCodecs -> wgpu texture -> read the pixels back.
//! Passes only if every texture shows the frame number that its timestamp promises.
use std::{cell::RefCell, io::Cursor, rc::Rc};

use futures_channel::{mpsc, oneshot};
use js_sys::{Promise, Uint8Array};
use matroska_demuxer::{Frame, MatroskaFile};
use wasm_bindgen::{JsCast, prelude::*};
use wasm_bindgen_futures::JsFuture;
use web_sys::{EncodedVideoChunk, EncodedVideoChunkInit, EncodedVideoChunkType, HtmlCanvasElement, VideoDecoder, VideoDecoderConfig, VideoDecoderInit, VideoFrame};

const SIZE: u32 = 512;
const BLOCK: u32 = 64;
const FPS: f64 = 30.0;

fn text(e: impl std::fmt::Debug) -> JsValue { format!("{e:?}").into() }
fn now() -> f64 { js_sys::Date::now() }

/// Lets the browser run other work, then continues.
async fn pause() {
    let p = Promise::new(&mut |ok, _| {
        let set: js_sys::Function = js_sys::Reflect::get(&js_sys::global(), &"setTimeout".into()).unwrap().unchecked_into();
        set.call2(&JsValue::NULL, &ok, &0.into()).unwrap();
    });
    JsFuture::from(p).await.unwrap();
}

#[wasm_bindgen]
pub async fn run(file: Vec<u8>, canvas: HtmlCanvasElement, webgl: bool) -> Result<String, JsValue> {
    console_error_panic_hook::set_once();

    // 1. Read our container inside WASM.
    let mut mkv = MatroskaFile::open(Cursor::new(file)).map_err(text)?;
    let (mut f, mut chunks, mut geometry) = (Frame::default(), vec![], 0);
    while mkv.next_frame(&mut f).map_err(text)? {
        match f.track {
            1 => chunks.push((f.timestamp, f.is_keyframe == Some(true), std::mem::take(&mut f.data))),
            3 => geometry += 1,
            _ => {}
        }
    }

    // 2. Open the GPU.
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = if webgl { wgpu::Backends::GL } else { wgpu::Backends::BROWSER_WEBGPU };
    let instance = wgpu::Instance::new(desc);
    let surface = instance.create_surface(wgpu::SurfaceTarget::Canvas(canvas)).map_err(text)?;
    let adapter = instance.request_adapter(&wgpu::RequestAdapterOptions { compatible_surface: Some(&surface), ..Default::default() }).await.map_err(text)?;
    let limits = if webgl { wgpu::Limits::downlevel_webgl2_defaults() } else { wgpu::Limits::default() };
    let (device, queue) = adapter.request_device(&wgpu::DeviceDescriptor { required_limits: limits, ..Default::default() }).await.map_err(text)?;
    let extent = wgpu::Extent3d { width: SIZE, height: SIZE, depth_or_array_layers: 1 };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: None, size: extent, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm, view_formats: &[], texture_binding_view_dimension: None,
        usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
    });

    // 3. Decode. Frames arrive through a channel, errors through a cell.
    let (tx, mut rx) = mpsc::unbounded::<VideoFrame>();
    let failure = Rc::new(RefCell::new(None::<String>));
    let on_frame = Closure::<dyn FnMut(VideoFrame)>::new(move |v| tx.unbounded_send(v).unwrap());
    let seen = failure.clone();
    let on_error = Closure::<dyn FnMut(JsValue)>::new(move |e: JsValue| *seen.borrow_mut() = Some(format!("{e:?}")));
    let decoder = VideoDecoder::new(&VideoDecoderInit::new(on_error.as_ref().unchecked_ref(), on_frame.as_ref().unchecked_ref()))?;
    decoder.configure(&VideoDecoderConfig::new("vp09.00.31.08"))?;
    for (ms, key, data) in &chunks {
        let kind = if *key { EncodedVideoChunkType::Key } else { EncodedVideoChunkType::Delta };
        // Microseconds overflow the default i32 setter after 36 minutes, so use the f64 one.
        let init = EncodedVideoChunkInit::new(&Uint8Array::from(&data[..]), 0, kind);
        init.set_timestamp_f64(*ms as f64 * 1000.0);
        decoder.decode(&EncodedVideoChunk::new(&init)?)?;
    }
    let _flushed = decoder.flush();

    // 4. Copy each frame to the texture, read it back, compare.
    let (start, mut copying, mut wrong, mut got) = (now(), 0.0, vec![], 0u32);
    let mut colours_ok = true;
    while got < chunks.len() as u32 {
        let frame = loop {
            if let Some(e) = failure.borrow().as_ref() { return Err(text(e)); }
            if let Ok(v) = rx.try_recv() { break v; }
            if now() - start > 20_000.0 { return Err(format!("stalled after {got} frames").into()); }
            pause().await;
        };
        let expected = (frame.timestamp() / 1e6 * FPS).round() as u32;
        let t = now();
        queue.copy_external_image_to_texture(
            &wgpu::CopyExternalImageSourceInfo { source: wgpu::ExternalImageSource::VideoFrame(Clone::clone(&frame)), origin: wgpu::Origin2d::ZERO, flip_y: false },
            wgpu::CopyExternalImageDestInfo { texture: &texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All, color_space: wgpu::PredefinedColorSpace::Srgb, premultiplied_alpha: false },
            extent,
        );
        copying += now() - t;
        // (`Clone::clone` copies the handle. `frame.clone()` would make a second VideoFrame to close.)

        let row = SIZE * 4;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: (row * SIZE) as u64, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
        let mut enc = device.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(texture.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer: &buffer, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: None } }, extent);
        queue.submit([enc.finish()]);
        // Close only after submit. On WebGL the copy waits for it, and a closed frame copies as blank.
        frame.close();
        let (done, mut mapped) = oneshot::channel();
        buffer.map_async(wgpu::MapMode::Read, .., move |r| { let _ = done.send(r); });
        loop {
            device.poll(wgpu::PollType::Poll).map_err(text)?;
            if let Some(r) = mapped.try_recv().map_err(text)? { r.map_err(text)?; break; }
            pause().await;
        }
        let px = buffer.get_mapped_range(..).map_err(text)?;
        let at = |x: u32, y: u32| { let i = (y * row + x * 4) as usize; [px[i], px[i + 1], px[i + 2]] };
        let shown = (0..8).fold(0, |n, i| n << 1 | (at(i * BLOCK + BLOCK / 2, BLOCK / 2)[1] > 127) as u32);
        if shown != expected { wrong.push((expected, shown)); }
        for (i, want) in [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255]].iter().enumerate() {
            let c = at(i as u32 * 128 + 64, SIZE - BLOCK / 2);
            colours_ok &= c.iter().zip(want).all(|(a, b)| a.abs_diff(*b) < 40);
        }
        got += 1;
    }
    decoder.close()?;
    let info = adapter.get_info();
    Ok(format!(
        "{{\"ok\":{},\"backend\":\"{:?}\",\"gpu\":\"{}\",\"frames\":{got},\"geometryPackets\":{geometry},\"wrong\":\"{wrong:?}\",\"coloursAndOrientation\":{colours_ok},\"copyMsPerFrame\":{:.3},\"totalMsPerFrameWithReadback\":{:.2}}}",
        wrong.is_empty() && colours_ok && got == 90 && geometry == 90, info.backend, info.name.replace('"', "'"), copying / got as f64, (now() - start) / got as f64
    ))
}
