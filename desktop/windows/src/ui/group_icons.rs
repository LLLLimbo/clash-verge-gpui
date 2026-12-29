use std::{collections::HashMap, io::Cursor, sync::Arc};

use gpui::{AppContext as _, Context, RenderImage, Task};
use image::{Frame, ImageFormat, ImageReader, Limits, RgbaImage};
use resvg::{tiny_skia, usvg};

use super::Workspace;
use crate::shell::Shell;

const SIDE: u32 = 96;

#[derive(Default)]
pub(super) struct Icons {
    pub images: HashMap<String, Arc<RenderImage>>,
    loader: Option<Task<()>>,
}

impl Workspace {
    pub(super) fn load_group_icons(&mut self, cx: &Context<Self>) {
        if self.group_icons.loader.is_some() {
            return;
        }
        let state = &cx.global::<Shell>().state;
        let Some(view) = &state.view else {
            return;
        };
        if !view.groups.iter().chain(view.global.iter()).any(|g| g.icon.is_some()) {
            return;
        }
        let generation = state.generation;
        let mut incoming = cx.global::<Shell>().client.group_icons(generation);
        self.group_icons.loader = Some(cx.spawn(async move |owner, cx| {
            while let Some((name, bytes)) = incoming.recv().await {
                let Some(icon) = cx.background_spawn(async move { decode(&bytes) }).await else {
                    continue;
                };
                if owner
                    .update(cx, |this, cx| {
                        if this.profile_generation == generation {
                            this.group_icons.images.insert(name, Arc::new(icon));
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
    }
}

fn decode(data: &[u8]) -> Option<RenderImage> {
    let mut pixels = match image::guess_format(data).ok() {
        Some(format @ (ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP | ImageFormat::Gif)) => {
            let mut reader = ImageReader::with_format(Cursor::new(data), format);
            let mut limits = Limits::default();
            limits.max_image_width = Some(2048);
            limits.max_image_height = Some(2048);
            limits.max_alloc = Some(24 * 1024 * 1024);
            reader.limits(limits);
            reader.decode().ok()?.thumbnail(SIDE, SIDE).into_rgba8()
        }
        None => svg(std::str::from_utf8(data).ok()?)?,
        _ => return None,
    };
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Some(RenderImage::new([Frame::new(pixels)]))
}

fn svg(source: &str) -> Option<RgbaImage> {
    let options = usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    };
    let tree = usvg::Tree::from_str(source, &options).ok()?;
    let size = tree.size();
    let scale = SIDE as f32 / size.width().max(size.height());
    let mut buffer = tiny_skia::Pixmap::new(SIDE, SIDE)?;
    let transform = tiny_skia::Transform::from_row(
        scale,
        0.,
        0.,
        scale,
        (SIDE as f32 - size.width() * scale) / 2.,
        (SIDE as f32 - size.height() * scale) / 2.,
    );
    resvg::render(&tree, transform, &mut buffer.as_mut());
    let mut result = RgbaImage::new(SIDE, SIDE);
    for (out, pixel) in result.pixels_mut().zip(buffer.pixels()) {
        let color = pixel.demultiply();
        *out = image::Rgba([color.red(), color.green(), color.blue(), color.alpha()]);
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn svg_icons_use_a_bounded_transparent_canvas() {
        let source = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 12">
            <rect width="24" height="12" fill="red"/>
        </svg>"#;
        let image = svg(source).unwrap();
        assert_eq!(image.dimensions(), (SIDE, SIDE));
        assert_eq!(image.get_pixel(0, 0).0, [0, 0, 0, 0]);
        assert_eq!(image.get_pixel(40, 40).0, [255, 0, 0, 255]);
        assert!(decode(b"bad image").is_none());
    }
}
