//! The live page as layers (engine patch 0025). The engine sends the tiles WebRender
//! draws (changed rows only) and, with each composited frame, its surfaces bottom
//! first (transform, clip, the scroll frame each moves with) and every scroll frame's
//! offset, range and displayport. A viewer keeps the tiles and draws the surfaces the
//! last shown frame names. A wheel moves only the page's own scroll layers before the
//! engine answers; fixed layers stay put because they are surfaces of their own.
//! Positions are the browser window's device pixels, relative to the page's top left
//! once drawn.
use crate::browser_scroll::StickyLayer;
use kanto_contracts::browser::{BrowserBox, BrowserPageScroll, BrowserVideoScroll};
use std::collections::HashMap;

/// What a surface moves with.
pub const ROLE_STILL: u8 = 0;
pub const ROLE_SCROLL: u8 = 1;
pub const ROLE_STICKY: u8 = 2;
/// Content of more than one scroll frame in one surface: never moved on its own.
pub const ROLE_MIXED: u8 = 3;

const CODEC_LZ4: u8 = 1;
const MAX_TILE_SIDE: i32 = 4096;
const MAX_TILE_INDEX: i32 = 1 << 16;
const MAX_SURFACES: usize = 1024;
/// Pixel bytes all tiles may hold together.
const MAX_TILE_BYTES: usize = 768 * 1024 * 1024;
const SCROLL_ROOT: u8 = 1;
const SCROLL_SNAP: u8 = 4;
const SCROLL_HIDDEN_X: u8 = 8;
const SCROLL_HIDDEN_Y: u8 = 16;
/// Closer than this, two edges meet.
const TOUCH: f32 = 0.01;
/// A sticky layer this close to where the page's scroll layers put it moves with them.
const HELD: f32 = 0.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LayerError;

impl std::fmt::Display for LayerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The live page sent a layer message this viewer cannot read.")
    }
}

impl std::error::Error for LayerError {}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], LayerError> {
        let end = self.at.checked_add(count).ok_or(LayerError)?;
        let bytes = self.bytes.get(self.at..end).ok_or(LayerError)?;
        self.at = end;
        Ok(bytes)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], LayerError> {
        self.take(N)?.try_into().map_err(|_| LayerError)
    }

    fn u8(&mut self) -> Result<u8, LayerError> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, LayerError> {
        Ok(u16::from_le_bytes(self.array()?))
    }

    fn u32(&mut self) -> Result<u32, LayerError> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    fn i32(&mut self) -> Result<i32, LayerError> {
        Ok(i32::from_le_bytes(self.array()?))
    }

    fn u64(&mut self) -> Result<u64, LayerError> {
        Ok(u64::from_le_bytes(self.array()?))
    }

    fn f32(&mut self) -> Result<f32, LayerError> {
        Ok(f32::from_le_bytes(self.array()?))
    }

    fn rect(&mut self) -> Result<[i32; 4], LayerError> {
        Ok([self.i32()?, self.i32()?, self.i32()?, self.i32()?])
    }

    fn rest(&mut self) -> &'a [u8] {
        let rest = &self.bytes[self.at.min(self.bytes.len())..];
        self.at = self.bytes.len();
        rest
    }
}

/// One tile of a surface, named by the surface and its column and row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TileKey {
    pub surface: u64,
    pub x: i32,
    pub y: i32,
}

#[derive(Debug)]
struct Tile {
    /// The rows and columns drawn, x0, y0, x1, y1 in the tile's pixels.
    valid: [i32; 4],
    /// The whole tile, BGRA premultiplied.
    pixels: Vec<u8>,
    version: u64,
    /// What changed since a viewer last took it.
    dirty: Option<[i32; 4]>,
}

#[derive(Debug)]
struct Surface {
    tile_width: i32,
    tile_height: i32,
    opaque: bool,
    tiles: HashMap<(i32, i32), Tile>,
}

/// One surface of a composited frame: window pixels = tile pixels x scale + offset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameSurface {
    pub id: u64,
    pub scale_x: f32,
    pub scale_y: f32,
    pub offset_x: f32,
    pub offset_y: f32,
    /// x0, y0, x1, y1 in window pixels.
    pub clip: [i32; 4],
    pub kind: u8,
    pub scroll_id: u64,
    pub pipeline: u64,
}

/// A scroll frame as the frame's scroll sample left it, in CSS pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollFrame {
    pub id: u64,
    pub layers_id: u64,
    pub root: bool,
    pub snap: bool,
    pub hidden_x: bool,
    pub hidden_y: bool,
    /// Device pixels per CSS pixel.
    pub zoom: f32,
    /// x, y, destination x, y, range min x, y, max x, y.
    pub values: [f32; 8],
    /// The displayport: x, y, width, height.
    pub port: [f32; 4],
}

#[derive(Clone, Debug, PartialEq)]
pub struct LayerFrame {
    pub counter: u64,
    /// CLOCK_MONOTONIC microseconds when the engine composited it.
    pub captured: u64,
    /// The page in the window: x, y, width, height.
    pub crop: [i32; 4],
    pub surfaces: Vec<FrameSurface>,
    pub scrolls: Vec<ScrollFrame>,
}

/// One tile to draw: `source` in the tile's pixels (x0, y0, x1, y1), `dest` in page
/// pixels (x, y, width, height).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DrawTile {
    pub key: TileKey,
    pub version: u64,
    pub source: [i32; 4],
    pub dest: [f32; 4],
}

/// A surface to draw: its tiles inside `clip` (page pixels, x, y, width, height).
/// `moves` marks the root page's own scroll layers, which a wheel moves, with its
/// sticky layers while they sit where the page puts them.
#[derive(Clone, Debug, PartialEq)]
pub struct DrawSurface {
    pub id: u64,
    pub kind: u8,
    pub clip: [f32; 4],
    pub moves: bool,
    pub opaque: bool,
    pub tiles: Vec<DrawTile>,
}

/// Tiles to draw inside one clip, already where they go.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub clip: [f32; 4],
    pub opaque: bool,
    pub tiles: Vec<DrawTile>,
}

/// A tile's pixels: `tile_width` x `tile_height`, BGRA premultiplied, of which `valid`
/// was drawn.
pub struct TilePixels<'a> {
    pub tile_width: i32,
    pub tile_height: i32,
    pub valid: [i32; 4],
    pub pixels: &'a [u8],
}

#[derive(Debug, Default)]
pub struct Layers {
    surfaces: HashMap<u64, Surface>,
    frame: Option<LayerFrame>,
    synced: bool,
    version: u64,
    bytes: usize,
}

impl Layers {
    /// Whether the layers are a full copy: from the engine's reset on, with nothing missed.
    pub fn synced(&self) -> bool {
        self.synced
    }

    /// Messages were missed: wait for the engine's next full copy.
    pub fn lost(&mut self) {
        self.synced = false;
    }

    pub fn frame(&self) -> Option<&LayerFrame> {
        self.frame.as_ref()
    }

    /// Applies one engine message. True when it was a frame, which may now be drawn.
    /// A message that does not fit what is held leaves the layers out of sync until
    /// the engine's next full copy.
    pub fn apply(&mut self, data: &[u8]) -> Result<bool, LayerError> {
        let Some((&kind, body)) = data.split_first() else {
            return Err(LayerError);
        };
        if kind == b'W' {
            self.surfaces.clear();
            self.frame = None;
            self.bytes = 0;
            self.synced = true;
            return Ok(false);
        }
        if !self.synced {
            return Ok(false);
        }
        let result = self.apply_synced(kind, body);
        if result.is_err() {
            self.synced = false;
        }
        result
    }

    fn apply_synced(&mut self, kind: u8, body: &[u8]) -> Result<bool, LayerError> {
        let mut read = Reader { bytes: body, at: 0 };
        match kind {
            b'G' => {
                let id = read.u64()?;
                let (tile_width, tile_height) = (read.i32()?, read.i32()?);
                let flags = read.u8()?;
                if !(1..=MAX_TILE_SIDE).contains(&tile_width)
                    || !(1..=MAX_TILE_SIDE).contains(&tile_height)
                {
                    return Err(LayerError);
                }
                let opaque = flags & 1 != 0;
                if let Some(surface) = self.surfaces.get_mut(&id).filter(|surface| {
                    (surface.tile_width, surface.tile_height) == (tile_width, tile_height)
                }) {
                    surface.opaque = opaque;
                    return Ok(false);
                }
                self.remove_surface(id);
                if self.surfaces.len() >= MAX_SURFACES {
                    return Err(LayerError);
                }
                self.surfaces.insert(
                    id,
                    Surface {
                        tile_width,
                        tile_height,
                        opaque,
                        tiles: HashMap::new(),
                    },
                );
                Ok(false)
            }
            b'D' => {
                let id = read.u64()?;
                self.remove_surface(id);
                Ok(false)
            }
            b'X' => {
                let id = read.u64()?;
                let (x, y) = (read.i32()?, read.i32()?);
                if let Some(tile) = self
                    .surfaces
                    .get_mut(&id)
                    .and_then(|surface| surface.tiles.remove(&(x, y)))
                {
                    self.bytes -= tile.pixels.len();
                }
                Ok(false)
            }
            b'T' => {
                self.tile(&mut read)?;
                Ok(false)
            }
            b'L' => {
                self.frame = Some(parse_frame(&mut read)?);
                Ok(true)
            }
            // A newer engine's message this viewer does not use.
            _ => Ok(false),
        }
    }

    fn remove_surface(&mut self, id: u64) {
        if let Some(surface) = self.surfaces.remove(&id) {
            self.bytes -= surface
                .tiles
                .values()
                .map(|tile| tile.pixels.len())
                .sum::<usize>();
        }
    }

    fn tile(&mut self, read: &mut Reader<'_>) -> Result<(), LayerError> {
        let id = read.u64()?;
        let (x, y) = (read.i32()?, read.i32()?);
        let (valid, dirty) = (read.rect()?, read.rect()?);
        let (codec, length) = (read.u8()?, read.u32()? as usize);
        let packed = read.rest();
        let surface = self.surfaces.get_mut(&id).ok_or(LayerError)?;
        let (width, height) = (surface.tile_width, surface.tile_height);
        let inside = |rect: [i32; 4], within: [i32; 4]| {
            within[0] <= rect[0]
                && rect[0] <= rect[2]
                && rect[2] <= within[2]
                && within[1] <= rect[1]
                && rect[1] <= rect[3]
                && rect[3] <= within[3]
        };
        if x.abs() > MAX_TILE_INDEX
            || y.abs() > MAX_TILE_INDEX
            || !inside(valid, [0, 0, width, height])
            || !inside(dirty, valid)
            || dirty[0] == dirty[2]
            || dirty[1] == dirty[3]
            || codec != CODEC_LZ4
        {
            return Err(LayerError);
        }
        let row = (dirty[2] - dirty[0]) as usize * 4;
        if length != row * (dirty[3] - dirty[1]) as usize {
            return Err(LayerError);
        }
        let raw = lz4_flex::block::decompress(packed, length).map_err(|_| LayerError)?;
        if raw.len() != length {
            return Err(LayerError);
        }
        let size = width as usize * height as usize * 4;
        if !surface.tiles.contains_key(&(x, y)) {
            if self.bytes + size > MAX_TILE_BYTES {
                return Err(LayerError);
            }
            self.bytes += size;
        }
        self.version += 1;
        let tile = surface.tiles.entry((x, y)).or_insert_with(|| Tile {
            valid,
            pixels: vec![0; size],
            version: 0,
            dirty: None,
        });
        let stride = width as usize * 4;
        for (index, line) in raw.chunks_exact(row).enumerate() {
            let at = (dirty[1] as usize + index) * stride + dirty[0] as usize * 4;
            tile.pixels[at..at + row].copy_from_slice(line);
        }
        tile.valid = valid;
        tile.version = self.version;
        tile.dirty = Some(match tile.dirty {
            Some(was) => [
                was[0].min(dirty[0]),
                was[1].min(dirty[1]),
                was[2].max(dirty[2]),
                was[3].max(dirty[3]),
            ],
            None => dirty,
        });
        Ok(())
    }

    pub fn tile_pixels(&self, key: TileKey) -> Option<TilePixels<'_>> {
        let surface = self.surfaces.get(&key.surface)?;
        let tile = surface.tiles.get(&(key.x, key.y))?;
        Some(TilePixels {
            tile_width: surface.tile_width,
            tile_height: surface.tile_height,
            valid: tile.valid,
            pixels: &tile.pixels,
        })
    }

    pub fn has_tile(&self, key: TileKey) -> bool {
        self.surfaces
            .get(&key.surface)
            .is_some_and(|surface| surface.tiles.contains_key(&(key.x, key.y)))
    }

    /// What changed in a tile since this was last asked, x0, y0, x1, y1 in its pixels.
    pub fn take_dirty(&mut self, key: TileKey) -> Option<[i32; 4]> {
        self.surfaces
            .get_mut(&key.surface)?
            .tiles
            .get_mut(&(key.x, key.y))?
            .dirty
            .take()
    }

    /// The root page's scroll frame in the last frame, when there is exactly one.
    fn root(&self) -> Option<&ScrollFrame> {
        let frame = self.frame.as_ref()?;
        let mut roots = frame.scrolls.iter().filter(|scroll| scroll.root);
        let root = roots.next()?;
        roots.next().is_none().then_some(root)
    }

    /// Where the root page's scroll layers sit in the last frame (offset x, y).
    fn root_offset(&self) -> Option<(f32, f32)> {
        let frame = self.frame.as_ref()?;
        let root = self.root()?;
        frame
            .surfaces
            .iter()
            .find(|surface| surface.kind == ROLE_SCROLL && of_root(surface, root))
            .map(|surface| (surface.offset_x, surface.offset_y))
    }

    /// Whether a wheel moves a frame surface: the root page's scroll layers, and its
    /// sticky layers while the engine does not hold them apart.
    fn moves(&self, surface: &FrameSurface, base: Option<(f32, f32)>) -> bool {
        self.root().is_some_and(|root| {
            of_root(surface, root)
                && match surface.kind {
                    ROLE_SCROLL => true,
                    ROLE_STICKY => base.is_some_and(|base| held(surface, base).is_none()),
                    _ => false,
                }
        })
    }

    /// The root page's sticky layers that show in the last frame, in page pixels.
    pub fn sticky(&self) -> Vec<StickyLayer> {
        let (Some(frame), Some(root), Some(base)) = (&self.frame, self.root(), self.root_offset())
        else {
            return Vec::new();
        };
        let [x, y, width, height] = frame.crop;
        frame
            .surfaces
            .iter()
            .filter(|surface| {
                surface.kind == ROLE_STICKY && of_root(surface, root) && self.shows(frame, surface)
            })
            .map(|surface| {
                let left = surface.clip[0].max(x);
                let top = surface.clip[1].max(y);
                let right = surface.clip[2].min(x + width);
                let bottom = surface.clip[3].min(y + height);
                StickyLayer {
                    area: BrowserBox {
                        x: left - x,
                        y: top - y,
                        width: (right - left).max(0) as u32,
                        height: (bottom - top).max(0) as u32,
                    },
                    held: held(surface, base).map(f64::from),
                }
            })
            .collect()
    }

    /// The last frame's surfaces as they are drawn, bottom first.
    pub fn draw(&self) -> Vec<DrawSurface> {
        let Some(frame) = &self.frame else {
            return Vec::new();
        };
        let [crop_x, crop_y, crop_width, crop_height] = frame.crop.map(|value| value as f32);
        let base = self.root_offset();
        let mut drawn = Vec::new();
        for placed in &frame.surfaces {
            let Some(surface) = self.surfaces.get(&placed.id) else {
                continue;
            };
            let clip = [
                (placed.clip[0] as f32 - crop_x).max(0.),
                (placed.clip[1] as f32 - crop_y).max(0.),
                (placed.clip[2] as f32 - crop_x).min(crop_width),
                (placed.clip[3] as f32 - crop_y).min(crop_height),
            ];
            if clip[2] <= clip[0] || clip[3] <= clip[1] {
                continue;
            }
            let moves = self.moves(placed, base);
            // A moving layer brings up to a viewport of rows past its clip.
            let reach = if moves { crop_height } else { 0. };
            let mut tiles: Vec<DrawTile> = surface
                .tiles
                .iter()
                .filter(|(_, tile)| tile.valid[0] < tile.valid[2] && tile.valid[1] < tile.valid[3])
                .map(|(&(x, y), tile)| {
                    let left = (x * surface.tile_width + tile.valid[0]) as f32;
                    let top = (y * surface.tile_height + tile.valid[1]) as f32;
                    DrawTile {
                        key: TileKey {
                            surface: placed.id,
                            x,
                            y,
                        },
                        version: tile.version,
                        source: tile.valid,
                        dest: [
                            left * placed.scale_x + placed.offset_x - crop_x,
                            top * placed.scale_y + placed.offset_y - crop_y,
                            (tile.valid[2] - tile.valid[0]) as f32 * placed.scale_x,
                            (tile.valid[3] - tile.valid[1]) as f32 * placed.scale_y,
                        ],
                    }
                })
                .filter(|tile| {
                    let [x, y, width, height] = tile.dest;
                    x < clip[2]
                        && x + width > clip[0]
                        && y < clip[3] + reach
                        && y + height > clip[1] - reach
                })
                .collect();
            tiles.sort_by_key(|tile| (tile.key.y, tile.key.x));
            drawn.push(DrawSurface {
                id: placed.id,
                kind: placed.kind,
                clip: [clip[0], clip[1], clip[2] - clip[0], clip[3] - clip[1]],
                moves,
                opaque: surface.opaque,
                tiles,
            });
        }
        drawn
    }

    /// Where the root page is scrolled and how many rows past the viewport its tiles
    /// hold, for the wheel prediction, with the picture's width and height. Without one
    /// root page whose layers can move on their own, nothing is predicted.
    pub fn root_scroll(&self) -> (Option<BrowserVideoScroll>, u32, u32) {
        let Some(frame) = &self.frame else {
            return (None, 0, 0);
        };
        let (width, rows) = (frame.crop[2].max(0) as u32, frame.crop[3].max(0) as u32);
        match self.root_rows(frame) {
            Some(scroll) => (Some(scroll), width, scroll.above + rows + scroll.below),
            None => (None, width, rows),
        }
    }

    fn root_rows(&self, frame: &LayerFrame) -> Option<BrowserVideoScroll> {
        let root = self.root()?;
        let zoom = root.zoom;
        if !(zoom > 0. && zoom.is_finite()) || !root.values.iter().all(|value| value.is_finite()) {
            return None;
        }
        let [x, y, to_x, to_y, min_x, min_y, max_x, max_y] =
            root.values.map(|value| f64::from(value * zoom));
        let page = BrowserPageScroll {
            x,
            y,
            to_x,
            to_y,
            min_x,
            min_y,
            max_x,
            max_y,
            snap: root.snap,
            locked_x: root.hidden_x,
            locked_y: root.hidden_y,
        };
        let draw = self.draw();
        let crop_height = frame.crop[3] as f32;
        let moving: Vec<&FrameSurface> = frame
            .surfaces
            .iter()
            .filter(|surface| surface.kind == ROLE_SCROLL && of_root(surface, root))
            .collect();
        // A surface mixing scroll frames would show content moving that must not, and
        // a zoomed or split layer is not worth guessing. Sticky layers move with these
        // or are held apart and drawn where they are.
        let movable = frame
            .surfaces
            .iter()
            .all(|surface| surface.kind != ROLE_MIXED || !self.shows(frame, surface))
            && moving.iter().all(|surface| {
                (surface.scale_x - 1.).abs() < TOUCH
                    && (surface.scale_y - 1.).abs() < TOUCH
                    && (surface.offset_x - moving[0].offset_x).abs() < TOUCH
                    && (surface.offset_y - moving[0].offset_y).abs() < TOUCH
            });
        let scrolled: Vec<&DrawSurface> = draw
            .iter()
            .filter(|surface| surface.moves && surface.kind == ROLE_SCROLL)
            .collect();
        let area = scrolled.first().map(|surface| surface.clip);
        let (above, below) = match area {
            Some([left, top, width, height]) if movable => {
                let rects: Vec<[f32; 4]> = scrolled
                    .iter()
                    .flat_map(|surface| surface.tiles.iter())
                    .map(|tile| {
                        let [x, y, w, h] = tile.dest;
                        [x, y, x + w, y + h]
                    })
                    .collect();
                let bottom = top + height;
                let mut above = coverage(&rects, left, left + width, top, false).min(crop_height);
                let mut below = coverage(&rects, left, left + width, bottom, true).min(crop_height);
                let [_, port_y, _, port_height] = root.port;
                if port_height > 0. && port_y.is_finite() && port_height.is_finite() {
                    let at = root.values[1];
                    above = above.min(((at - port_y) * zoom).max(0.));
                    below = below.min(((port_y + port_height - at) * zoom - height).max(0.));
                }
                (above.floor() as u32, below.floor() as u32)
            }
            _ => (0, 0),
        };
        Some(BrowserVideoScroll {
            above,
            below,
            overscan: movable && area.is_some(),
            page: Some(page),
        })
    }

    /// Whether a frame surface shows anything inside the page.
    fn shows(&self, frame: &LayerFrame, surface: &FrameSurface) -> bool {
        let [x, y, width, height] = frame.crop;
        let clip = surface.clip;
        self.surfaces
            .get(&surface.id)
            .is_some_and(|held| !held.tiles.is_empty())
            && clip[0].max(x) < clip[2].min(x + width)
            && clip[1].max(y) < clip[3].min(y + height)
    }
}

fn of_root(surface: &FrameSurface, root: &ScrollFrame) -> bool {
    surface.scroll_id == root.id && surface.pipeline == root.layers_id
}

/// How many rows the engine holds a sticky layer down from where the page's scroll
/// layers at `base` put it (up when negative), or None while it sits there. Held
/// sideways, it is held by none, so nothing takes it for free.
fn held(surface: &FrameSurface, (x, y): (f32, f32)) -> Option<f32> {
    let (dx, dy) = (surface.offset_x - x, surface.offset_y - y);
    if dx.abs() < HELD && dy.abs() < HELD {
        None
    } else if dx.abs() < HELD {
        Some(dy)
    } else {
        Some(0.)
    }
}

/// Rows past `edge` (down when `down`) that `rects` (x0, y0, x1, y1) cover across
/// x0 to x1 without a gap.
fn coverage(rects: &[[f32; 4]], x0: f32, x1: f32, edge: f32, down: bool) -> f32 {
    if x1 <= x0 {
        return 0.;
    }
    let mut edges: Vec<f32> = rects
        .iter()
        .flat_map(|rect| [rect[1], rect[3]])
        .filter(|&y| {
            if down {
                y > edge + TOUCH
            } else {
                y < edge - TOUCH
            }
        })
        .collect();
    edges.sort_by(|a, b| if down { a.total_cmp(b) } else { b.total_cmp(a) });
    edges.dedup_by(|a, b| (*a - *b).abs() < TOUCH);
    let mut at = edge;
    for next in edges {
        let (top, bottom) = if down { (at, next) } else { (next, at) };
        let mut spans: Vec<(f32, f32)> = rects
            .iter()
            .filter(|rect| rect[1] <= top + TOUCH && rect[3] >= bottom - TOUCH)
            .map(|rect| (rect[0], rect[2]))
            .collect();
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut reach = x0;
        for (start, end) in spans {
            if start > reach + TOUCH {
                break;
            }
            reach = reach.max(end);
        }
        if reach < x1 - TOUCH {
            break;
        }
        at = next;
    }
    (at - edge).abs()
}

fn parse_frame(read: &mut Reader<'_>) -> Result<LayerFrame, LayerError> {
    let counter = read.u64()?;
    let captured = read.u64()?;
    let crop = read.rect()?;
    if crop[2] < 0 || crop[3] < 0 {
        return Err(LayerError);
    }
    // The stamp of the root page, the same as a picture's; the scroll frames say more.
    let stamp = usize::from(read.u16()?);
    read.take(stamp)?;
    let count = usize::from(read.u16()?);
    let mut surfaces = Vec::with_capacity(count.min(MAX_SURFACES));
    for _ in 0..count {
        let id = read.u64()?;
        let (scale_x, scale_y, offset_x, offset_y) =
            (read.f32()?, read.f32()?, read.f32()?, read.f32()?);
        let clip = read.rect()?;
        let kind = read.u8()?;
        let (scroll_id, pipeline) = (read.u64()?, read.u64()?);
        if ![scale_x, scale_y, offset_x, offset_y]
            .iter()
            .all(|value| value.is_finite())
        {
            return Err(LayerError);
        }
        surfaces.push(FrameSurface {
            id,
            scale_x,
            scale_y,
            offset_x,
            offset_y,
            clip,
            kind,
            scroll_id,
            pipeline,
        });
    }
    let count = usize::from(read.u16()?);
    let mut scrolls = Vec::with_capacity(count.min(64));
    for _ in 0..count {
        let id = read.u64()?;
        let layers_id = read.u64()?;
        let flags = read.u8()?;
        let zoom = read.f32()?;
        let mut values = [0.; 8];
        for value in &mut values {
            *value = read.f32()?;
        }
        let port = [read.f32()?, read.f32()?, read.f32()?, read.f32()?];
        scrolls.push(ScrollFrame {
            id,
            layers_id,
            root: flags & SCROLL_ROOT != 0,
            snap: flags & SCROLL_SNAP != 0,
            hidden_x: flags & SCROLL_HIDDEN_X != 0,
            hidden_y: flags & SCROLL_HIDDEN_Y != 0,
            zoom,
            values,
            port,
        });
    }
    Ok(LayerFrame {
        counter,
        captured,
        crop,
        surfaces,
        scrolls,
    })
}

/// What to draw for a view: the surfaces with the root page's scroll layers moved up
/// by `offset` rows, then each box that stays put drawn again from the layers as they
/// were. Clips never move: content moves under them.
pub fn place(surfaces: &[DrawSurface], offset: f32, still: &[BrowserBox]) -> Vec<Group> {
    let mut groups = Vec::new();
    let mut pass = |shift: f32, bound: Option<[f32; 4]>| {
        for surface in surfaces {
            let [x, y, width, height] = surface.clip;
            let mut clip = [x, y, x + width, y + height];
            if let Some([bx, by, bw, bh]) = bound {
                clip = [
                    clip[0].max(bx),
                    clip[1].max(by),
                    clip[2].min(bx + bw),
                    clip[3].min(by + bh),
                ];
            }
            if clip[2] <= clip[0] || clip[3] <= clip[1] {
                continue;
            }
            let moved = if surface.moves { shift } else { 0. };
            let tiles: Vec<DrawTile> = surface
                .tiles
                .iter()
                .map(|tile| {
                    let mut tile = *tile;
                    tile.dest[1] -= moved;
                    tile
                })
                .filter(|tile| {
                    let [tx, ty, tw, th] = tile.dest;
                    tx < clip[2] && tx + tw > clip[0] && ty < clip[3] && ty + th > clip[1]
                })
                .collect();
            if !tiles.is_empty() {
                groups.push(Group {
                    clip: [clip[0], clip[1], clip[2] - clip[0], clip[3] - clip[1]],
                    opaque: surface.opaque,
                    tiles,
                });
            }
        }
    };
    pass(offset, None);
    if offset != 0. {
        for b in still {
            pass(
                0.,
                Some([b.x as f32, b.y as f32, b.width as f32, b.height as f32]),
            );
        }
    }
    groups
}

/// The drawn part of a tile as tight rows, BGRA or RGBA, premultiplied or straight.
pub fn tile_rect_pixels(
    tile: &TilePixels<'_>,
    rect: [i32; 4],
    rgba: bool,
    straight: bool,
) -> Vec<u8> {
    let stride = tile.tile_width as usize * 4;
    let mut out =
        Vec::with_capacity(((rect[2] - rect[0]) * (rect[3] - rect[1])).max(0) as usize * 4);
    for row in rect[1]..rect[3] {
        let at = row as usize * stride + rect[0] as usize * 4;
        let line = &tile.pixels[at..at + (rect[2] - rect[0]) as usize * 4];
        for pixel in line.chunks_exact(4) {
            let [mut b, mut g, mut r, a] = [pixel[0], pixel[1], pixel[2], pixel[3]];
            if straight && a != 0 && a != 255 {
                let undo = |value: u8| {
                    ((u32::from(value) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8
                };
                [b, g, r] = [undo(b), undo(g), undo(r)];
            }
            if rgba {
                std::mem::swap(&mut b, &mut r);
            }
            out.extend([b, g, r, a]);
        }
    }
    out
}

#[cfg(test)]
mod tests;
