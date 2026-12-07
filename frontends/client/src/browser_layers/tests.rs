use super::*;

fn surface_message(id: u64, tile_width: i32, tile_height: i32, flags: u8) -> Vec<u8> {
    let mut message = vec![b'G'];
    message.extend(id.to_le_bytes());
    message.extend(tile_width.to_le_bytes());
    message.extend(tile_height.to_le_bytes());
    message.push(flags);
    message
}

fn tile_message(
    id: u64,
    x: i32,
    y: i32,
    valid: [i32; 4],
    dirty: [i32; 4],
    pixel: [u8; 4],
) -> Vec<u8> {
    let mut message = vec![b'T'];
    message.extend(id.to_le_bytes());
    message.extend(x.to_le_bytes());
    message.extend(y.to_le_bytes());
    for value in valid.into_iter().chain(dirty) {
        message.extend(value.to_le_bytes());
    }
    let count = ((dirty[2] - dirty[0]) * (dirty[3] - dirty[1])) as usize;
    let raw: Vec<u8> = std::iter::repeat_n(pixel, count).flatten().collect();
    message.push(1);
    message.extend((raw.len() as u32).to_le_bytes());
    message.extend(lz4_flex::block::compress(&raw));
    message
}

#[derive(Clone, Copy)]
struct Placed {
    id: u64,
    offset: (f32, f32),
    clip: [i32; 4],
    kind: u8,
    scroll: u64,
}

struct Scroll {
    flags: u8,
    zoom: f32,
    y: f32,
    port: [f32; 4],
}

const PIPELINE: u64 = 7;

fn frame_message(crop: [i32; 4], surfaces: &[Placed], scrolls: &[Scroll]) -> Vec<u8> {
    let mut message = vec![b'L'];
    message.extend(3u64.to_le_bytes());
    message.extend(1_000u64.to_le_bytes());
    for value in crop {
        message.extend(value.to_le_bytes());
    }
    // An empty stamp.
    message.extend(0u16.to_le_bytes());
    message.extend((surfaces.len() as u16).to_le_bytes());
    for surface in surfaces {
        message.extend(surface.id.to_le_bytes());
        for value in [1., 1., surface.offset.0, surface.offset.1] {
            message.extend(f32::to_le_bytes(value));
        }
        for value in surface.clip {
            message.extend(value.to_le_bytes());
        }
        message.push(surface.kind);
        message.extend(surface.scroll.to_le_bytes());
        message.extend(PIPELINE.to_le_bytes());
    }
    message.extend((scrolls.len() as u16).to_le_bytes());
    for scroll in scrolls {
        message.extend(5u64.to_le_bytes());
        message.extend(PIPELINE.to_le_bytes());
        message.push(scroll.flags);
        let values = [scroll.zoom, 0., scroll.y, 0., scroll.y, 0., 0., 0., 1000.];
        for value in values.into_iter().chain(scroll.port) {
            message.extend(value.to_le_bytes());
        }
    }
    message
}

fn synced() -> Layers {
    let mut layers = Layers::default();
    layers.apply(b"W").unwrap();
    layers
}

#[test]
fn messages_before_a_reset_are_skipped_and_tiles_keep_their_rows() {
    let mut layers = Layers::default();
    assert_eq!(layers.apply(&surface_message(1, 8, 4, 0)), Ok(false));
    assert!(!layers.synced());
    layers.apply(b"W").unwrap();
    layers.apply(&surface_message(1, 8, 4, 0)).unwrap();
    layers
        .apply(&tile_message(
            1,
            0,
            0,
            [0, 0, 8, 4],
            [2, 1, 4, 3],
            [1, 2, 3, 4],
        ))
        .unwrap();
    let key = TileKey {
        surface: 1,
        x: 0,
        y: 0,
    };
    let tile = layers.tile_pixels(key).unwrap();
    let at = |x: usize, y: usize| &tile.pixels[(y * 8 + x) * 4..(y * 8 + x) * 4 + 4];
    assert_eq!(at(2, 1), [1, 2, 3, 4]);
    assert_eq!(at(3, 2), [1, 2, 3, 4]);
    assert_eq!(at(4, 2), [0, 0, 0, 0]);
    assert_eq!(at(2, 3), [0, 0, 0, 0]);
    assert_eq!(layers.take_dirty(key), Some([2, 1, 4, 3]));
    assert_eq!(layers.take_dirty(key), None);
    layers
        .apply(&[b'X', 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0])
        .unwrap();
    assert!(!layers.has_tile(key));
}

#[test]
fn a_tile_that_does_not_fit_waits_for_the_next_full_copy() {
    let mut layers = synced();
    let unknown = tile_message(9, 0, 0, [0, 0, 8, 4], [0, 0, 8, 4], [0; 4]);
    assert_eq!(layers.apply(&unknown), Err(LayerError));
    assert!(!layers.synced());
    layers.apply(&surface_message(1, 8, 4, 0)).unwrap();
    layers.apply(b"W").unwrap();
    layers.apply(&surface_message(1, 8, 4, 0)).unwrap();
    // Dirty rows outside the drawn ones.
    let outside = tile_message(1, 0, 0, [0, 0, 8, 2], [0, 0, 8, 4], [0; 4]);
    assert_eq!(layers.apply(&outside), Err(LayerError));
}

fn page(tiles: std::ops::RangeInclusive<i32>, port: [f32; 4]) -> Layers {
    let mut layers = synced();
    layers.apply(&surface_message(1, 200, 50, 1)).unwrap();
    for y in tiles {
        layers
            .apply(&tile_message(
                1,
                0,
                y,
                [0, 0, 200, 50],
                [0, 0, 200, 50],
                [9, 9, 9, 255],
            ))
            .unwrap();
    }
    let scroll = Placed {
        id: 1,
        offset: (0., 0.),
        clip: [0, 0, 200, 100],
        kind: ROLE_SCROLL,
        scroll: 5,
    };
    let root = Scroll {
        flags: 1,
        zoom: 2.,
        y: 100.,
        port,
    };
    assert_eq!(
        layers.apply(&frame_message([0, 0, 200, 100], &[scroll], &[root])),
        Ok(true)
    );
    layers
}

#[test]
fn the_root_page_holds_the_rows_its_tiles_cover_past_the_viewport() {
    let layers = page(-1..=2, [0., 60., 100., 200.]);
    let (scroll, width, height) = layers.root_scroll();
    let scroll = scroll.unwrap();
    assert!(scroll.overscan);
    assert_eq!((scroll.above, scroll.below), (50, 50));
    assert_eq!((width, height), (200, 200));
    let page = scroll.page.unwrap();
    assert_eq!((page.y, page.max_y), (200., 2000.));
}

#[test]
fn the_displayport_bounds_the_rows_a_viewer_may_show() {
    let layers = page(-1..=2, [0., 90., 100., 80.]);
    let scroll = layers.root_scroll().0.unwrap();
    // (100 - 90) x 2 above; (90 + 80 - 100) x 2 - 100 below.
    assert_eq!((scroll.above, scroll.below), (20, 40));
}

#[test]
fn a_missing_tile_ends_the_rows_past_the_viewport() {
    let mut layers = page(-1..=2, [0., 0., 0., 0.]);
    assert_eq!(layers.root_scroll().0.unwrap().below, 50);
    // Only half a row below the viewport.
    layers
        .apply(&tile_message(
            1,
            0,
            2,
            [0, 0, 100, 50],
            [0, 0, 100, 50],
            [0; 4],
        ))
        .unwrap();
    assert_eq!(layers.root_scroll().0.unwrap().below, 0);
}

#[test]
fn a_layer_mixing_scroll_frames_in_view_stops_prediction() {
    let mut layers = page(-1..=2, [0., 0., 0., 0.]);
    layers.apply(&surface_message(2, 200, 50, 0)).unwrap();
    layers
        .apply(&tile_message(
            2,
            0,
            0,
            [0, 0, 200, 50],
            [0, 0, 200, 50],
            [0; 4],
        ))
        .unwrap();
    let scroll = Placed {
        id: 1,
        offset: (0., 0.),
        clip: [0, 0, 200, 100],
        kind: ROLE_SCROLL,
        scroll: 5,
    };
    let mixed = Placed {
        id: 2,
        kind: ROLE_MIXED,
        scroll: 0,
        ..scroll
    };
    let root = Scroll {
        flags: 1,
        zoom: 2.,
        y: 100.,
        port: [0.; 4],
    };
    layers
        .apply(&frame_message([0, 0, 200, 100], &[scroll, mixed], &[root]))
        .unwrap();
    assert!(!layers.root_scroll().0.unwrap().overscan);
}

#[test]
fn tiles_go_where_the_transform_puts_them_inside_the_page() {
    let mut layers = synced();
    layers.apply(&surface_message(1, 256, 128, 0)).unwrap();
    layers
        .apply(&tile_message(
            1,
            0,
            1,
            [0, 4, 256, 128],
            [0, 4, 256, 128],
            [0; 4],
        ))
        .unwrap();
    let still = Placed {
        id: 1,
        offset: (10., -50.),
        clip: [0, 0, 1000, 1000],
        kind: ROLE_STILL,
        scroll: 0,
    };
    layers
        .apply(&frame_message([10, 20, 256, 200], &[still], &[]))
        .unwrap();
    let draw = layers.draw();
    assert_eq!(draw.len(), 1);
    assert_eq!(draw[0].clip, [0., 0., 256., 200.]);
    assert!(!draw[0].moves);
    // 1 x 128 + 4 - 50 - 20.
    assert_eq!(draw[0].tiles[0].dest, [0., 62., 256., 124.]);
    assert_eq!(draw[0].tiles[0].source, [0, 4, 256, 128]);
    let (scroll, width, height) = layers.root_scroll();
    assert_eq!((scroll, width, height), (None, 256, 200));
}

#[test]
fn a_view_moves_the_page_layers_and_redraws_boxes_that_stay_put() {
    let tile = |surface: u64, y: f32| DrawTile {
        key: TileKey {
            surface,
            x: 0,
            y: 0,
        },
        version: 1,
        source: [0, 0, 100, 100],
        dest: [0., y, 100., 100.],
    };
    let surfaces = [
        DrawSurface {
            id: 1,
            kind: ROLE_SCROLL,
            clip: [0., 0., 100., 100.],
            moves: true,
            opaque: true,
            tiles: vec![tile(1, 0.), tile(1, 100.)],
        },
        DrawSurface {
            id: 2,
            kind: ROLE_STILL,
            clip: [0., 0., 100., 20.],
            moves: false,
            opaque: false,
            tiles: vec![tile(2, 0.)],
        },
    ];
    let header = BrowserBox {
        x: 0,
        y: 0,
        width: 100,
        height: 10,
    };
    let groups = place(&surfaces, 30., &[header]);
    assert_eq!(groups.len(), 4);
    assert_eq!(
        groups[0]
            .tiles
            .iter()
            .map(|t| t.dest[1])
            .collect::<Vec<_>>(),
        [-30., 70.]
    );
    assert_eq!(groups[1].tiles[0].dest[1], 0.);
    // The box drawn again from the layers as they were.
    assert_eq!(groups[2].clip, [0., 0., 100., 10.]);
    assert_eq!(groups[2].tiles[0].dest[1], 0.);
    assert_eq!(place(&surfaces, 0., &[header]).len(), 2);
}

#[test]
fn a_sticky_layer_moves_with_the_page_until_the_engine_holds_it() {
    let mut layers = page(-1..=2, [0., 0., 0., 0.]);
    layers.apply(&surface_message(2, 200, 50, 0)).unwrap();
    layers
        .apply(&tile_message(
            2,
            0,
            0,
            [0, 0, 200, 20],
            [0, 0, 200, 20],
            [0; 4],
        ))
        .unwrap();
    let scroll = Placed {
        id: 1,
        offset: (0., 0.),
        clip: [0, 0, 200, 100],
        kind: ROLE_SCROLL,
        scroll: 5,
    };
    let header = |y: f32| Placed {
        id: 2,
        offset: (0., y),
        clip: [0, 0, 200, 20],
        kind: ROLE_STICKY,
        ..scroll
    };
    let root = || Scroll {
        flags: 1,
        zoom: 2.,
        y: 100.,
        port: [0.; 4],
    };
    layers
        .apply(&frame_message(
            [0, 0, 200, 100],
            &[scroll, header(0.)],
            &[root()],
        ))
        .unwrap();
    assert!(layers.draw().iter().all(|surface| surface.moves));
    let area = BrowserBox {
        x: 0,
        y: 0,
        width: 200,
        height: 20,
    };
    assert_eq!(layers.sticky(), vec![StickyLayer { area, held: None }]);
    // Stuck to the top while the page scrolls on: drawn where it is, and the page
    // can still be predicted.
    layers
        .apply(&frame_message(
            [0, 0, 200, 100],
            &[scroll, header(40.)],
            &[root()],
        ))
        .unwrap();
    let draw = layers.draw();
    assert!(draw[0].moves && !draw[1].moves);
    assert_eq!(layers.sticky()[0].held, Some(40.));
    assert!(layers.root_scroll().0.unwrap().overscan);
}

#[test]
fn tile_pixels_convert_for_each_viewer() {
    let pixels = [64, 32, 16, 128, 1, 2, 3, 255];
    let tile = TilePixels {
        tile_width: 2,
        tile_height: 1,
        valid: [0, 0, 2, 1],
        pixels: &pixels,
    };
    assert_eq!(
        tile_rect_pixels(&tile, [0, 0, 2, 1], true, false),
        [16, 32, 64, 128, 3, 2, 1, 255]
    );
    assert_eq!(
        tile_rect_pixels(&tile, [0, 0, 1, 1], false, true),
        [128, 64, 32, 128]
    );
}
