# Truncation keeps every run

Source: crates.io `gpui` 0.2.1, checksum
`4d6cc8eeb8b75347d602fb1919e2c42f26c43c2a75d71b46200a8c24e8ba4c4c`.

`src/elements/text.rs` truncates a copy of the text runs on each measure. Before,
the measure closure cut its captured runs in place. Taffy measures one text more
than once, so a narrow pass (say "Ori…") left the runs a few bytes long, and the
full-width pass shaped "Orion" with only "Ori" in the run's weight and colour; the
rest fell back to the default. Every `text_ellipsis` label with its own weight or
colour showed it, first seen on the sidebar's bot names.

# Test bounds are per frame

`src/window.rs`: `Frame::clear` also empties `debug_bounds` (test-support only).
The window swaps two frames and clears the next one before painting, but the
published crate never emptied its `debug_bounds`, so `VisualTestContext::debug_bounds`
kept answering for an element a frame two draws back painted. Whether a test saw a
removed element then hung on how many frames happened to be drawn: the composer's
"composer-place" in a bot chat and "composer-worktree" with no branch looked drawn
after an unrelated change added a frame.

# Video pictures as surfaces

`surface()` draws video pictures on every platform, not only CoreVideo buffers on
macOS, so the live browser view never sends a decoded picture through the CPU just
to show it. `SurfaceSource` (`src/elements/surface.rs`) carries:

- `Surface` (macOS): a CVPixelBuffer, now 420v (video range) as well as 420f. The
  Metal and blade shaders take the range from the pixel format instead of asserting
  full range.
- `Dmabuf` (Linux): a VA-API picture exported as two dmabufs, R8 luma and GR88
  chroma. `src/platform/blade/blade_surfaces.rs` imports each decoder surface once
  through blade-graphics' dmabuf import (`vendor/blade-graphics`), hands it over
  between queue families around each draw, keeps the picture alive until the GPU is
  done with the draw, and frees imports unused for 30 draws.
- `D3d11` (Windows): an NV12 texture shared through an NT handle and a keyed mutex.
  `src/platform/windows/directx_renderer/surfaces.rs` opens it once per key, checks
  the adapter LUID and reads it under the mutex through R8 and R8G8 views.
- `Nv12` (Linux, Windows): an NV12 picture in memory, uploaded once per version into
  two textures.

Every shader turns YCbCr into RGB with the rows `ycbcr_to_rgb` makes (BT.601,
limited or full range). `Window::surface_support` says what a window can draw,
`Window::prepare_surface` imports a picture before it is painted so a failure shows
up front, and `Window::take_surface_failure` reports a picture that could not be
drawn. The DirectX renderer drew no surfaces before; `build.rs` compiles the new
`surface` shader module.

Nothing else differs from the published crate.
