//! The live page's layers drawn with WebGL (`kanto_client::browser_layers`): a
//! texture per tile, updated only where it changed, and each surface's tiles drawn
//! inside its clip. It draws into a canvas of its own, which the page's canvas copies,
//! so sizing, pointer mapping and snapshots stay the canvas's.
use js_sys::{Float32Array, Object, Reflect};
use kanto_client::browser_layers::{place, tile_rect_pixels, DrawSurface, Layers, TileKey};
use kanto_client::browser_scroll::StickyLayer;
use kanto_contracts::browser::{BrowserBox, BrowserVideoScroll};
use std::collections::HashMap;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{
    HtmlCanvasElement, WebGlBuffer, WebGlProgram, WebGlRenderingContext as Gl, WebGlShader,
    WebGlTexture, WebGlUniformLocation,
};

const VERTEX: &str = "attribute vec2 a_position;
attribute vec2 a_texel;
uniform vec2 u_size;
varying vec2 v_texel;
void main() {
    vec2 clip = a_position / u_size * 2.0 - 1.0;
    gl_Position = vec4(clip.x, -clip.y, 0.0, 1.0);
    v_texel = a_texel;
}";

const FRAGMENT: &str = "precision mediump float;
uniform sampler2D u_tile;
varying vec2 v_texel;
void main() {
    gl_FragColor = texture2D(u_tile, v_texel);
}";

struct Texture {
    texture: WebGlTexture,
    width: i32,
    height: i32,
}

pub(super) struct GlLayers {
    layers: Layers,
    canvas: HtmlCanvasElement,
    gl: Gl,
    program: WebGlProgram,
    buffer: WebGlBuffer,
    size: WebGlUniformLocation,
    position: u32,
    texel: u32,
    textures: HashMap<TileKey, Texture>,
    /// What the last shown frame draws, and the page's size in device pixels.
    shown: Vec<DrawSurface>,
    width: u32,
    rows: u32,
}

fn shader(gl: &Gl, kind: u32, source: &str) -> Option<WebGlShader> {
    let shader = gl.create_shader(kind)?;
    gl.shader_source(&shader, source);
    gl.compile_shader(&shader);
    gl.get_shader_parameter(&shader, Gl::COMPILE_STATUS)
        .as_bool()
        .unwrap_or(false)
        .then_some(shader)
}

impl GlLayers {
    pub(super) fn new() -> Option<Self> {
        let document = web_sys::window()?.document()?;
        let canvas: HtmlCanvasElement = document.create_element("canvas").ok()?.dyn_into().ok()?;
        let options = Object::new();
        for (name, value) in [
            ("alpha", true),
            ("premultipliedAlpha", true),
            ("antialias", false),
            ("depth", false),
        ] {
            let _ = Reflect::set(
                &options,
                &JsValue::from_str(name),
                &JsValue::from_bool(value),
            );
        }
        let gl: Gl = canvas
            .get_context_with_context_options("webgl", &options)
            .ok()??
            .dyn_into()
            .ok()?;
        let program = gl.create_program()?;
        gl.attach_shader(&program, &shader(&gl, Gl::VERTEX_SHADER, VERTEX)?);
        gl.attach_shader(&program, &shader(&gl, Gl::FRAGMENT_SHADER, FRAGMENT)?);
        gl.link_program(&program);
        if !gl
            .get_program_parameter(&program, Gl::LINK_STATUS)
            .as_bool()
            .unwrap_or(false)
        {
            return None;
        }
        let position = u32::try_from(gl.get_attrib_location(&program, "a_position")).ok()?;
        let texel = u32::try_from(gl.get_attrib_location(&program, "a_texel")).ok()?;
        let size = gl.get_uniform_location(&program, "u_size")?;
        let buffer = gl.create_buffer()?;
        // Tiles arrive premultiplied, as the blend expects.
        gl.pixel_storei(Gl::UNPACK_PREMULTIPLY_ALPHA_WEBGL, 0);
        Some(Self {
            layers: Layers::default(),
            canvas,
            gl,
            program,
            buffer,
            size,
            position,
            texel,
            textures: HashMap::new(),
            shown: Vec::new(),
            width: 0,
            rows: 0,
        })
    }

    /// Applies one layer message. True when a frame to show arrived and is ready to draw.
    pub(super) fn apply(&mut self, bytes: &[u8], show: bool) -> bool {
        match self.layers.apply(bytes) {
            Ok(true) if show => {
                self.present();
                true
            }
            _ => false,
        }
    }

    /// Messages were missed: the engine sends a full copy next.
    pub(super) fn lost(&mut self) {
        self.layers.lost();
    }

    /// Forgets everything; the next full copy starts over.
    pub(super) fn reset(&mut self) {
        for texture in std::mem::take(&mut self.textures).into_values() {
            self.gl.delete_texture(Some(&texture.texture));
        }
        self.layers = Layers::default();
        self.shown.clear();
    }

    /// Where the root page is scrolled, with the picture's width and height.
    pub(super) fn root_scroll(&self) -> (Option<BrowserVideoScroll>, u32, u32) {
        self.layers.root_scroll()
    }

    /// The root page's sticky layers in the last frame.
    pub(super) fn sticky(&self) -> Vec<StickyLayer> {
        self.layers.sticky()
    }

    pub(super) fn size(&self) -> (u32, u32) {
        (self.width, self.rows)
    }

    /// Uploads what changed in the tiles the new frame draws, and frees the textures of
    /// tiles the engine dropped.
    fn present(&mut self) {
        let gl = &self.gl;
        let shown = self.layers.draw();
        for tile in shown.iter().flat_map(|surface| surface.tiles.iter()) {
            let Some(pixels) = self.layers.tile_pixels(tile.key) else {
                continue;
            };
            let (width, height) = (pixels.tile_width, pixels.tile_height);
            let fresh = self
                .textures
                .get(&tile.key)
                .is_none_or(|texture| (texture.width, texture.height) != (width, height));
            if fresh {
                let Some(texture) = gl.create_texture() else {
                    continue;
                };
                gl.bind_texture(Gl::TEXTURE_2D, Some(&texture));
                for (name, value) in [
                    (Gl::TEXTURE_MIN_FILTER, Gl::NEAREST),
                    (Gl::TEXTURE_MAG_FILTER, Gl::NEAREST),
                    (Gl::TEXTURE_WRAP_S, Gl::CLAMP_TO_EDGE),
                    (Gl::TEXTURE_WRAP_T, Gl::CLAMP_TO_EDGE),
                ] {
                    gl.tex_parameteri(Gl::TEXTURE_2D, name, value as i32);
                }
                let _ = gl
                    .tex_image_2d_with_i32_and_i32_and_i32_and_format_and_type_and_opt_u8_array(
                        Gl::TEXTURE_2D,
                        0,
                        Gl::RGBA as i32,
                        width,
                        height,
                        0,
                        Gl::RGBA,
                        Gl::UNSIGNED_BYTE,
                        None,
                    );
                if let Some(old) = self.textures.insert(
                    tile.key,
                    Texture {
                        texture,
                        width,
                        height,
                    },
                ) {
                    gl.delete_texture(Some(&old.texture));
                }
            }
            let Some(pixels) = self.layers.tile_pixels(tile.key) else {
                continue;
            };
            let valid = pixels.valid;
            // A new texture takes the whole drawn part; an old one what changed.
            let changed = self.layers.take_dirty(tile.key);
            let rect = if fresh { Some(valid) } else { changed };
            let (Some(rect), Some(texture)) = (rect, self.textures.get(&tile.key)) else {
                continue;
            };
            let Some(pixels) = self.layers.tile_pixels(tile.key) else {
                continue;
            };
            let data = tile_rect_pixels(&pixels, rect, true, false);
            gl.bind_texture(Gl::TEXTURE_2D, Some(&texture.texture));
            let _ = gl.tex_sub_image_2d_with_i32_and_i32_and_u32_and_type_and_opt_u8_array(
                Gl::TEXTURE_2D,
                0,
                rect[0],
                rect[1],
                rect[2] - rect[0],
                rect[3] - rect[1],
                Gl::RGBA,
                Gl::UNSIGNED_BYTE,
                Some(&data),
            );
        }
        let layers = &self.layers;
        self.textures.retain(|key, texture| {
            let kept = layers.has_tile(*key);
            if !kept {
                gl.delete_texture(Some(&texture.texture));
            }
            kept
        });
        let crop = self.layers.frame().map_or([0; 4], |frame| frame.crop);
        (self.width, self.rows) = (crop[2].max(0) as u32, crop[3].max(0) as u32);
        self.shown = shown;
    }

    /// Draws the shown frame with the root page's scroll layers moved by `offset` rows
    /// and the boxes in `still` as they were. None when there is nothing to draw.
    pub(super) fn render(&self, offset: f32, still: &[BrowserBox]) -> Option<&HtmlCanvasElement> {
        let (width, rows) = (self.width, self.rows);
        if width == 0 || rows == 0 {
            return None;
        }
        if self.canvas.width() != width || self.canvas.height() != rows {
            self.canvas.set_width(width);
            self.canvas.set_height(rows);
        }
        let gl = &self.gl;
        gl.viewport(0, 0, width as i32, rows as i32);
        gl.disable(Gl::SCISSOR_TEST);
        gl.clear_color(0., 0., 0., 0.);
        gl.clear(Gl::COLOR_BUFFER_BIT);
        gl.use_program(Some(&self.program));
        gl.uniform2f(Some(&self.size), width as f32, rows as f32);
        gl.enable(Gl::BLEND);
        gl.blend_func(Gl::ONE, Gl::ONE_MINUS_SRC_ALPHA);
        gl.enable(Gl::SCISSOR_TEST);
        gl.active_texture(Gl::TEXTURE0);
        gl.bind_buffer(Gl::ARRAY_BUFFER, Some(&self.buffer));
        gl.enable_vertex_attrib_array(self.position);
        gl.enable_vertex_attrib_array(self.texel);
        gl.vertex_attrib_pointer_with_i32(self.position, 2, Gl::FLOAT, false, 16, 0);
        gl.vertex_attrib_pointer_with_i32(self.texel, 2, Gl::FLOAT, false, 16, 8);
        for group in place(&self.shown, offset, still) {
            let [x, y, w, h] = group.clip;
            let (left, top) = (x.round(), y.round());
            let (right, bottom) = ((x + w).round(), (y + h).round());
            gl.scissor(
                left as i32,
                rows as i32 - bottom as i32,
                (right - left) as i32,
                (bottom - top) as i32,
            );
            for tile in &group.tiles {
                let Some(texture) = self.textures.get(&tile.key) else {
                    continue;
                };
                let [dx, dy, dw, dh] = tile.dest;
                let (tw, th) = (texture.width as f32, texture.height as f32);
                let [s0, t0, s1, t1] = [
                    tile.source[0] as f32 / tw,
                    tile.source[1] as f32 / th,
                    tile.source[2] as f32 / tw,
                    tile.source[3] as f32 / th,
                ];
                let (x0, y0, x1, y1) = (dx, dy, dx + dw, dy + dh);
                let vertices = [
                    x0, y0, s0, t0, x1, y0, s1, t0, x0, y1, s0, t1, //
                    x0, y1, s0, t1, x1, y0, s1, t0, x1, y1, s1, t1,
                ];
                gl.bind_texture(Gl::TEXTURE_2D, Some(&texture.texture));
                gl.buffer_data_with_array_buffer_view(
                    Gl::ARRAY_BUFFER,
                    &Float32Array::from(&vertices[..]),
                    Gl::STREAM_DRAW,
                );
                gl.draw_arrays(Gl::TRIANGLES, 0, 6);
            }
        }
        Some(&self.canvas)
    }
}
