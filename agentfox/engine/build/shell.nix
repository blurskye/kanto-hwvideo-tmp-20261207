# The engine devShells (agentfox/flake.nix: engine for x86_64, engine-aarch64):
# Firefox built by the compat toolchain (agentfox/compat) against Debian bullseye
# alone, so the engine runs on glibc 2.31 and names no /nix/store path. The
# configure flags are build.nix's (nixpkgs' Firefox minus its system libraries)
# with the host, the target and two paths replaced, no ONNX Runtime (mozconfig) and
# no sndio.
#
# scripts/build.sh evals AGENTFOX_ENGINE_PRE_CONFIGURE before each command, in the
# source directory, after setting $state_dir (the mozbuild state directory). It
# makes one links directory, AGENTFOX_ENGINE_COMPAT, for every program and
# directory configure records: about:buildconfig (in omni.ja) shows CC, CXX, RUSTC
# and the configure options, environment ones (CC, HOST_CC, WASM_CC...) included,
# so they name that directory instead of the store. build.sh writes it in place of
# @COMPAT@ in AGENTFOX_ENGINE_CONFIGURE_FLAGS.
{
  pkgs,
  compat,
  rustBin,
  arch,
}:
let
  inherit (pkgs) lib;
  c = compat.${arch};
  t = c.arch.triple;
  firefox = import ./build.nix { inherit pkgs; };
  flag =
    prefix:
    lib.removePrefix prefix (
      lib.findFirst (lib.hasPrefix prefix) (throw "build.nix has no ${prefix} flag") firefox.configureFlags
    );
  replaced = [
    "--host="
    "--target="
    "--with-libclang-path="
    "--with-wasi-sysroot="
    # Dropped, not replaced: the engine is built without ONNX Runtime (mozconfig).
    "--with-onnx-runtime="
    # Dropped: sndio is OpenBSD's sound system, and Debian bullseye's libsndio-dev
    # has no sndio.pc, so configure stops. Linux keeps PulseAudio, ALSA and JACK.
    "--enable-sndio"
  ];
  configureFlags =
    builtins.filter (f: !lib.any (prefix: lib.hasPrefix prefix f) replaced) firefox.configureFlags
    ++ [
      "--host=x86_64-pc-linux-gnu"
      "--target=${c.arch.firefox}"
      "--with-libclang-path=@COMPAT@/libclang"
      "--with-wasi-sysroot=@COMPAT@/wasi-sysroot"
    ];
  # Mozilla's minimum is 1.90. The official toolchain has the aarch64 target's
  # standard library prebuilt.
  rust = rustBin.stable."1.97.1".minimal.override { targets = [ c.arch.rust ]; };
  # nixpkgs' Firefox compiler for the RLBox (wasm2c) sandboxed libraries.
  wasm = pkgs.pkgsCross.wasm32-wasip1.stdenv.cc;
  # The host compiler (relrhack, nsinstall, wasm2c, and aarch64's build scripts and
  # proc macros) is nixpkgs' Firefox one, HOST_CC and HOST_CXX. Its clang wrapper
  # names nixpkgs' ld.so as the interpreter and finds the linker on PATH, where
  # nixpkgs' Firefox build puts this LLVM bintools wrapper: an ld.lld that gives each
  # program a RUNPATH to the store libraries it links, libstdc++ among them. PATH here
  # starts with the plain ld.lld below, so host programs linked with configure's
  # -fuse-ld=lld had no RUNPATH, and nixpkgs' ld.so found no libstdc++.so.6. -B puts
  # the wrapped ld.lld (and ld) ahead of PATH for the host compiler alone.
  hostLinker = pkgs.pkgsBuildBuild.rustc.llvmPackages.bintools;
  hostCompiler =
    name: compiler:
    pkgs.writeShellScript "agentfox-host-${name}" ''
      exec ${compiler} -B${hostLinker}/bin "$@"
    '';
  linker = triple: "CARGO_TARGET_${lib.toUpper (builtins.replaceStrings [ "-" ] [ "_" ] triple)}_LINKER";
  links = {
    "bin/config-shell" = "${pkgs.bash}/bin/bash";
    "bin/${t}-clang" = "${c.toolchain}/bin/${t}-clang";
    "bin/${t}-clang++" = "${c.toolchain}/bin/${t}-clang++";
    "bin/${t}-pkg-config" = "${c.toolchain}/bin/${t}-pkg-config";
    "bin/rustc" = "${rust}/bin/rustc";
    "bin/cargo" = "${rust}/bin/cargo";
    # The host compiler, with its own linker (hostCompiler).
    "bin/cc" = hostCompiler "cc" firefox.env.HOST_CC;
    "bin/c++" = hostCompiler "c++" firefox.env.HOST_CXX;
    "bin/${wasm.targetPrefix}cc" = "${wasm}/bin/${wasm.targetPrefix}cc";
    "bin/${wasm.targetPrefix}c++" = "${wasm}/bin/${wasm.targetPrefix}c++";
    # Its linker: clang finds wasm-ld on PATH, and the wrapper brings none.
    "bin/wasm-ld" = "${c.toolchain.llvm.lld}/bin/wasm-ld";
    sysroot = "${c.debianSysroot}";
    libclang = flag "--with-libclang-path=";
    wasi-sysroot = flag "--with-wasi-sysroot=";
  }
  # The plain ld.lld by name: relrhack's real linker for the engine (configure asks the
  # target compiler with --print-prog-name=ld.lld, which searches PATH). It adds no
  # interpreter or RUNPATH of its own, so the engine keeps the standard interpreter and
  # only COMPAT_RPATH. The host compiler takes hostLinker's instead.
  // lib.listToAttrs (
    map (tool: lib.nameValuePair "bin/${tool}" "${c.toolchain}/bin/${tool}") [
      "ld.lld"
      "llvm-ar"
      "llvm-nm"
      "llvm-ranlib"
      "llvm-strip"
      "llvm-objcopy"
      "llvm-readelf"
      "llvm-objdump"
    ]
  );
  preConfigure = ''
    # agentfox/engine/build/shell.nix: the compat toolchain through one links directory.
    export AGENTFOX_ENGINE_COMPAT=''${AGENTFOX_ENGINE_COMPAT:-$state_dir/compat-${arch}}
    compat_links=(
      ${lib.concatStringsSep "\n" (lib.mapAttrsToList (name: target: "\"${name}=${target}\"") links)}
    )
    mkdir -p "$AGENTFOX_ENGINE_COMPAT/bin"
    for link in "''${compat_links[@]}"; do
      ln -sfn -- "''${link#*=}" "$AGENTFOX_ENGINE_COMPAT/''${link%%=*}"
    done
    export PATH=$AGENTFOX_ENGINE_COMPAT/bin:$PATH
    # stdenv exports CONFIG_SHELL as a store path. Firefox records explicitly
    # supplied configure options (including this one) in about:buildconfig.
    export CONFIG_SHELL=$AGENTFOX_ENGINE_COMPAT/bin/config-shell
    # Some of Firefox's LLVM tool probes ask HOST_CC for a program name, and
    # may fall back to native GNU binutils. Use tools that handle both targets.
    export AR=$AGENTFOX_ENGINE_COMPAT/bin/llvm-ar HOST_AR=$AGENTFOX_ENGINE_COMPAT/bin/llvm-ar
    export NM=$AGENTFOX_ENGINE_COMPAT/bin/llvm-nm STRIP=$AGENTFOX_ENGINE_COMPAT/bin/llvm-strip
    export OBJCOPY=$AGENTFOX_ENGINE_COMPAT/bin/llvm-objcopy READELF=$AGENTFOX_ENGINE_COMPAT/bin/llvm-readelf
    export LLVM_OBJDUMP=$AGENTFOX_ENGINE_COMPAT/bin/llvm-objdump
    export COMPAT_SYSROOT=$AGENTFOX_ENGINE_COMPAT/sysroot
    # Every engine ELF finds its siblings, then browser/lib.
    export COMPAT_RPATH='$ORIGIN:$ORIGIN/../lib'
    ${lib.optionalString c.arch.runsHere "export COMPAT_RUNNABLE='build_script_*' # cargo build scripts run here"}
    export CC=$AGENTFOX_ENGINE_COMPAT/bin/${t}-clang CXX=$AGENTFOX_ENGINE_COMPAT/bin/${t}-clang++
    export HOST_CC=$AGENTFOX_ENGINE_COMPAT/bin/cc HOST_CXX=$AGENTFOX_ENGINE_COMPAT/bin/c++
    export WASM_CC=$AGENTFOX_ENGINE_COMPAT/bin/${wasm.targetPrefix}cc
    export WASM_CXX=$AGENTFOX_ENGINE_COMPAT/bin/${wasm.targetPrefix}c++
    export PKG_CONFIG=$AGENTFOX_ENGINE_COMPAT/bin/${t}-pkg-config
    # bindgen's libclang reads the same sysroot, GCC 10's libstdc++ headers included.
    export BINDGEN_CFLAGS="--target=${t} --sysroot=$COMPAT_SYSROOT"
    # install-adblock.sh's own cargo build (mach sets these for its own).
    export ${linker c.arch.rust}=$CC
    ${lib.optionalString (!c.arch.runsHere) "export ${linker "x86_64-unknown-linux-gnu"}=$HOST_CC"}
    # As nixpkgs' Firefox preConfigure (build-mozilla-mach).
    if [[ -f sourcestamp.txt ]]; then
      MOZ_BUILD_DATE=$(head -n1 sourcestamp.txt)
      export MOZ_BUILD_DATE
    fi
    export MOZ_NOSPAM=1 MOZ_APP_REMOTINGNAME=agentfox MOZ_REQUIRE_SIGNING=
    export MACH_BUILD_PYTHON_NATIVE_PACKAGE_SOURCE=system
    unset AS
  '';
in
pkgs.mkShellNoCC {
  packages = [
    rust
    c.toolchain
  ]
  ++ (with pkgs; [
    rust-cbindgen
    nodejs
    python3
    perl
    gnum4
    nasm
    unzip
    which
    gnumake
    git
    jq
    # builder-engine.sh and the smokes.
    curl
    iproute2
    lsof
    nssTools
    openssl
    patchelf
    util-linux
    weston
    xz
    zstd
  ]);
  inherit (firefox) hardeningDisable;
  AGENTFOX_ENGINE_DEV_SHELL = "1";
  AGENTFOX_ENGINE_ARCH = arch;
  AGENTFOX_ENGINE_PRE_CONFIGURE = preConfigure;
  AGENTFOX_ENGINE_CONFIGURE_FLAGS = builtins.toJSON configureFlags;
  # builder-engine.sh runs the packaged x86_64 engine on this builder with its glibc.
  AGENTFOX_ENGINE_SYSROOT = "${c.debianSysroot}";
  AGENTFOX_STOCK_LOADER = pkgs.stdenv.cc.bintools.dynamicLinker;
  AGENTFOX_STOCK_LIBS = lib.makeLibraryPath (
    with pkgs;
    [
      alsa-lib
      dbus-glib
      gtk3
      libX11
      libXcomposite
      libXcursor
      libXdamage
      libXext
      libXfixes
      libXrandr
      libxcb
      libxkbcommon
      libglvnd
      libpulseaudio
      libva
      mesa
      stdenv.cc.cc.lib
      wayland
    ]
  );
}
