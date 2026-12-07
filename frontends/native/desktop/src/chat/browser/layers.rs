//! The live page drawn from its layers (`kanto_client::browser_layers`): each tile is
//! an image, each surface a clip that holds its tiles. The stream reader keeps the
//! tiles and makes images only for tiles that changed; a shown frame hands the view
//! what to draw.
use base64::{engine::general_purpose::STANDARD, Engine};
use gpui::{div, img, prelude::*, AnyElement, ObjectFit, RenderImage};
use kanto_client::browser_layers::{place, tile_rect_pixels, DrawSurface, Layers, TileKey};
use std::{collections::HashMap, sync::Arc};

/// One shown layer frame and the tile images it draws.
pub(super) struct LayerPicture {
    pub(super) surfaces: Vec<DrawSurface>,
    pub(super) images: HashMap<TileKey, Arc<RenderImage>>,
    /// Images no later picture draws, for the view to free from the sprite atlas.
    pub(super) dropped: Vec<Arc<RenderImage>>,
    /// The page in device pixels.
    pub(super) width: u32,
    pub(super) rows: u32,
}

/// The stream reader's copy of the layers and the images made from its tiles.
#[derive(Default)]
pub(super) struct LayerImages {
    layers: Layers,
    images: HashMap<TileKey, (u64, Arc<RenderImage>)>,
}

impl LayerImages {
    /// Applies one layer message. A frame that is to be shown comes back as a picture.
    pub(super) fn apply(&mut self, data: &str, show: bool) -> Option<LayerPicture> {
        let Ok(bytes) = STANDARD.decode(data) else {
            self.layers.lost();
            return None;
        };
        match self.layers.apply(&bytes) {
            Ok(true) if show => Some(self.picture()),
            _ => None,
        }
    }

    /// Messages were missed: the engine sends a full copy next.
    pub(super) fn lost(&mut self) {
        self.layers.lost();
    }

    fn picture(&mut self) -> LayerPicture {
        let surfaces = self.layers.draw();
        let mut images = HashMap::new();
        let mut dropped = Vec::new();
        for surface in &surfaces {
            for tile in &surface.tiles {
                let cached = self
                    .images
                    .get(&tile.key)
                    .filter(|(version, _)| *version == tile.version)
                    .map(|(_, image)| image.clone());
                let image = match cached {
                    Some(image) => image,
                    None => {
                        let Some(pixels) = self.layers.tile_pixels(tile.key) else {
                            continue;
                        };
                        // GPUI draws BGRA with straight alpha.
                        let data = tile_rect_pixels(&pixels, tile.source, false, !surface.opaque);
                        let [x0, y0, x1, y1] = tile.source;
                        let Some(buffer) =
                            image::RgbaImage::from_raw((x1 - x0) as u32, (y1 - y0) as u32, data)
                        else {
                            continue;
                        };
                        let image = Arc::new(RenderImage::new([image::Frame::new(buffer)]));
                        if let Some((_, old)) =
                            self.images.insert(tile.key, (tile.version, image.clone()))
                        {
                            dropped.push(old);
                        }
                        image
                    }
                };
                images.insert(tile.key, image);
            }
        }
        // Tiles the engine dropped leave the atlas too.
        let gone: Vec<TileKey> = self
            .images
            .keys()
            .filter(|key| !self.layers.has_tile(**key))
            .copied()
            .collect();
        for key in gone {
            if let Some((_, old)) = self.images.remove(&key) {
                dropped.push(old);
            }
        }
        let (_, width, _) = self.layers.root_scroll();
        let rows = self
            .layers
            .frame()
            .map_or(0, |frame| frame.crop[3].max(0) as u32);
        LayerPicture {
            surfaces,
            images,
            dropped,
            width,
            rows,
        }
    }
}

/// The picture's elements at `fit` window pixels per device pixel. Edges are rounded to
/// whole pixels so tiles meet without seams.
pub(super) fn draw(picture: &LayerPicture, fit: f32) -> Vec<AnyElement> {
    let round = |value: f32| (value * fit).round();
    place(&picture.surfaces, 0., &[])
        .into_iter()
        .map(|group| {
            let [x, y, width, height] = group.clip;
            let (left, top) = (round(x), round(y));
            let mut clip = div()
                .absolute()
                .left(gpui::px(left))
                .top(gpui::px(top))
                .w(gpui::px(round(x + width) - left))
                .h(gpui::px(round(y + height) - top))
                .overflow_hidden();
            for tile in &group.tiles {
                let Some(image) = picture.images.get(&tile.key) else {
                    continue;
                };
                let [tile_x, tile_y, tile_width, tile_height] = tile.dest;
                let (tile_left, tile_top) = (round(tile_x), round(tile_y));
                clip = clip.child(
                    img(image.clone())
                        .absolute()
                        .left(gpui::px(tile_left - left))
                        .top(gpui::px(tile_top - top))
                        .w(gpui::px(round(tile_x + tile_width) - tile_left))
                        .h(gpui::px(round(tile_y + tile_height) - tile_top))
                        .object_fit(ObjectFit::Fill),
                );
            }
            clip.into_any_element()
        })
        .collect()
}
