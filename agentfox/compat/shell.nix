# What the linux-compat devShell (kanto/build.nix) adds to the linux shell. For each
# target, x86_64-unknown-linux-gnu and aarch64-unknown-linux-gnu: a C and C++
# compiler, linker and pkg-config on the compat toolchain and its full sysroot
# (Debian bullseye plus kanto-ffmpeg, libva, libdrm, wayland, xkbcommon and the
# Vulkan loader). `cargo build --target <triple>` then links against glibc 2.31, with
# RUNPATH $ORIGIN/lib unless COMPAT_RPATH says otherwise. x86_64 build scripts link
# the same way and run on the builder on nixpkgs' glibc (toolchain.nix, COMPAT_RUNNABLE),
# and so does ffmpeg-sys-next's out/check, a program its build script compiles with the
# host's compiler and runs; proc-macros load into rustc, whose glibc is newer.
{ pkgs, compat }:
let
  inherit (pkgs) lib;
  forArch =
    c:
    let
      t = c.arch.triple;
      target = builtins.replaceStrings [ "-" ] [ "_" ] c.arch.rust;
      tool =
        name: program:
        pkgs.writeShellScript "kanto-compat-${c.arch.name}-${name}" ''
          export COMPAT_SYSROOT=${c.sysroot}
          export COMPAT_RPATH=''${COMPAT_RPATH-'$ORIGIN/lib'}
          ${lib.optionalString c.arch.runsHere "export COMPAT_RUNNABLE=\${COMPAT_RUNNABLE-'build_script_*:check'}"}
          exec ${c.toolchain}/bin/${program} "$@"
        '';
      cc = tool "cc" "${t}-clang";
    in
    {
      "CC_${target}" = cc;
      "CXX_${target}" = tool "c++" "${t}-clang++";
      "AR_${target}" = "${c.toolchain}/bin/llvm-ar";
      "CARGO_TARGET_${lib.toUpper target}_LINKER" = cc;
      "PKG_CONFIG_${target}" = tool "pkg-config" "${t}-pkg-config";
      "PKG_CONFIG_SYSROOT_DIR_${target}" = "${c.sysroot}";
      "PKG_CONFIG_LIBDIR_${target}" = lib.concatMapStringsSep ":" (dir: "${c.sysroot}/${dir}") [
        "usr/lib/${t}/pkgconfig"
        "usr/lib/pkgconfig"
        "usr/share/pkgconfig"
      ];
      "BINDGEN_EXTRA_CLANG_ARGS_${target}" = "--target=${t} --sysroot=${c.sysroot}";
    };
in
lib.foldl' (env: c: env // forArch c) {
  PKG_CONFIG_ALLOW_CROSS = "1";
  # bindgen asks a clang for the C search paths and adds them to every target's parse
  # (clang-sys's Clang::find). On PATH it would find nixpkgs' wrapped clang, which adds
  # nixpkgs' x86_64 glibc headers whatever the target, and aarch64's bindings then fail
  # on gnu/stubs-32.h. The plain clang 21 lists the sysroot's own for the --target and
  # --sysroot in BINDGEN_EXTRA_CLANG_ARGS_<target>.
  CLANG_PATH = "${compat.x86_64.toolchain.llvm.clang-unwrapped}/bin/clang";
  # scripts/package-browser.sh strips the driver with it (either architecture).
  KANTO_LLVM_STRIP = "${compat.x86_64.toolchain}/bin/llvm-strip";
} (lib.attrValues compat)
