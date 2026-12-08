# The Linux compat toolchain. Everything Kanto ships for Linux is built against
# Debian bullseye (glibc 2.31, GCC 10's libstdc++), so it runs on every
# distribution with glibc 2.31 or newer, and no output names /nix/store.
#
#   compat.<arch>.toolchain    <triple>-clang, -clang++, -pkg-config, meson/cmake cross files
#   compat.<arch>.sysroot      Debian's headers and libraries plus Kanto's own native libraries
#   compat.<arch>.debianSysroot  Debian's alone: the engine builds against it, so a change
#                              to Kanto's native libraries never rebuilds Firefox
#   compat.<arch>.native       what Kanto builds itself: libdrm, libva, wayland, xkbcommon,
#                              kanto-ffmpeg (with OpenH264), cage, the Vulkan loader
#   compat.<arch>.onnxruntime  ONNX Runtime, for the daemon only (the engine is built without)
#   compat.<arch>.browser      browser/ without the engine and the agentfox driver, with
#                              lib/fallback/ (software GL for a computer without any)
#   compat.<arch>.desktop      the desktop app's lib/ (and lib/newer-wins/)
# <arch> is x86_64 or aarch64; both build on an x86_64 builder.
{ pkgs }:
let
  arches = {
    x86_64 = {
      name = "x86_64";
      debian = "amd64";
      triple = "x86_64-linux-gnu";
      rust = "x86_64-unknown-linux-gnu";
      firefox = "x86_64-pc-linux-gnu";
      loader = "/lib64/ld-linux-x86-64.so.2";
      elfMachine = 62;
      # The builder is x86_64, so programs linked for it can run there through the
      # sysroot's own ld.so (toolchain.nix, COMPAT_RUNNABLE).
      runsHere = true;
    };
    aarch64 = {
      name = "aarch64";
      debian = "arm64";
      triple = "aarch64-linux-gnu";
      rust = "aarch64-unknown-linux-gnu";
      firefox = "aarch64-unknown-linux-gnu";
      loader = "/lib/ld-linux-aarch64.so.1";
      elfMachine = 183;
      runsHere = false;
    };
  };
  forArch =
    arch:
    let
      debian = import ./sysroot.nix { inherit pkgs arch; };
      toolchain = import ./toolchain.nix { inherit pkgs arch; };
      native = import ./native.nix {
        inherit pkgs arch toolchain;
        sysroot = debian.sysroot;
      };
      onnxruntime = import ./onnxruntime.nix { inherit pkgs arch; };
      runtime =
        kind:
        import ./runtime.nix {
          inherit pkgs arch kind native;
          debian = debian.root;
        };
    in
    {
      inherit
        arch
        toolchain
        native
        onnxruntime
        ;
      debian = debian.root;
      debianSysroot = debian.sysroot;
      sysroot = native.sysroot;
      browser = runtime "browser";
      desktop = runtime "desktop";
    };
in
builtins.mapAttrs (_: forArch) arches
