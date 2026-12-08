# The compat set's flake packages, <name>-<arch> (agentfox/flake.nix, kanto/flake.nix):
#   browser-runtime   browser/ without the engine and the driver (scripts/package-browser.sh)
#   desktop-runtime   the desktop app's lib/
#   kanto-ffmpeg      FFmpeg (LGPL) with OpenH264
#   onnxruntime       the daemon's ONNX Runtime: ORT_LIB_PATH=<out>/lib, its licence in <out>/LICENSE
{ lib, compat }:
lib.concatMapAttrs (arch: c: {
  "browser-runtime-${arch}" = c.browser;
  "desktop-runtime-${arch}" = c.desktop;
  "kanto-ffmpeg-${arch}" = c.native.ffmpeg;
  "onnxruntime-${arch}" = c.onnxruntime;
}) compat
