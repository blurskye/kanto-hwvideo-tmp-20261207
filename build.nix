{ pkgs, compat }:
let
  workspace = builtins.fromTOML (builtins.readFile ./Cargo.toml);
  dioxusVersion = pkgs.lib.removePrefix "=" workspace.workspace.dependencies.dioxus.version;
  rust = pkgs.rust-bin.stable."1.97.0".default.override {
    extensions = [
      "rust-src"
      "clippy"
      "rustfmt"
    ];
    targets = [
      "wasm32-unknown-unknown"
      # Check-only: the Linux-only AgentFox crate must still build on Windows and macOS.
      "x86_64-pc-windows-gnu"
      "aarch64-apple-darwin"
      # The Linux ARM64 package (linux-compat shell).
      "aarch64-unknown-linux-gnu"
    ];
  };
  # ARM64 is the device package; x86_64 runs the same application in the owned
  # hardware-accelerated Android emulator used for native acceptance.
  androidRust = rust.override { targets = [ "aarch64-linux-android" "x86_64-linux-android" ]; };
  dx = pkgs.stdenvNoCC.mkDerivation {
    pname = "dioxus-cli";
    version = dioxusVersion;
    src = pkgs.fetchurl {
      url = "https://github.com/DioxusLabs/dioxus/releases/download/v${dioxusVersion}/dx-x86_64-unknown-linux-gnu.tar.gz";
      hash = "sha256-Q2Pk7So/Hrf0040tWa7VnOQyccRMFrQl6SyJpkdh++c=";
    };
    sourceRoot = ".";
    nativeBuildInputs = [ pkgs.autoPatchelfHook ];
    buildInputs = [
      pkgs.stdenv.cc.cc
      pkgs.openssl
      pkgs.zlib
    ];
    installPhase = "install -Dm755 dx $out/bin/dx";
  };
  tailwind = pkgs.tailwindcss_4.overrideAttrs (_: {
    version = "4.1.5";
    src = pkgs.fetchurl {
      url = "https://github.com/tailwindlabs/tailwindcss/releases/download/v4.1.5/tailwindcss-linux-x64";
      hash = "sha256-nSWKd4bCL4VyrqIO01hI+MvvHQYnfk5rl62FYf/CHgc=";
    };
  });
  nativeTools = with pkgs; [
    pkg-config
    cmake
    gnumake
    clang
    libclang
    python3
    git
    curl
    zip
    unzip
    patchelf
  ];
  libraries = with pkgs; [
    openssl
    zlib
    fontconfig
    alsa-lib
    libpulseaudio
    libxkbcommon
  ];
  # GPUI (native desktop app) windowing, GPU and text libraries. Only the linux
  # shell builds it.
  gpuiLibraries = with pkgs; [
    wayland
    vulkan-loader
    libxcb
    libx11
    libxcursor
    libxrandr
    libxi
    freetype
    # The live browser picture decodes on VA-API through FFmpeg (the engine's FFmpeg build).
    ffmpeg-headless
    libva
  ];
  androidPins = builtins.fromJSON (builtins.readFile ./frontends/native/mobile/android/versions.json);
  # Flutter's Android plugins compile against these platforms and build tools.
  flutterSdk =
    (pkgs.androidenv.composeAndroidPackages {
      platformVersions = [
        "34"
        "35"
        "36"
      ];
      buildToolsVersions = [
        "34.0.0"
        "35.0.0"
        "36.0.0"
      ];
      includeNDK = true;
      ndkVersions = [ androidPins.ndkVersion ];
      # A Flutter plugin builds native code with CMake; the SDK is read-only, so it must come from Nix.
      cmakeVersions = [ "3.22.1" ];
      includeEmulator = false;
    }).androidsdk;
  androidEnv = sdkPackage:
    let
      androidHome = "${sdkPackage}/libexec/android-sdk";
      ndk = "${androidHome}/ndk/${androidPins.ndkVersion}";
      bin = "${ndk}/toolchains/llvm/prebuilt/linux-x86_64/bin";
      api = toString androidPins.minSdk;
      armClang = "${bin}/aarch64-linux-android${api}-clang";
      x86Clang = "${bin}/x86_64-linux-android${api}-clang";
      # OpenH264, the phone's software video decoder, is C++.
      armClangxx = "${bin}/aarch64-linux-android${api}-clang++";
      x86Clangxx = "${bin}/x86_64-linux-android${api}-clang++";
    in
    {
      JAVA_HOME = "${pkgs.jdk21}";
      ANDROID_HOME = androidHome;
      ANDROID_SDK_ROOT = androidHome;
      ANDROID_NDK_HOME = ndk;
      ANDROID_NDK_ROOT = ndk;
      CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER = armClang;
      CARGO_TARGET_X86_64_LINUX_ANDROID_LINKER = x86Clang;
      CC_aarch64_linux_android = armClang;
      CC_x86_64_linux_android = x86Clang;
      CXX_aarch64_linux_android = armClangxx;
      CXX_x86_64_linux_android = x86Clangxx;
      AR_aarch64_linux_android = "${bin}/llvm-ar";
      AR_x86_64_linux_android = "${bin}/llvm-ar";
    };
in
rec {
  linux = pkgs.mkShell {
    packages = [
      rust
      dx
      tailwind
      # The official Claude SDK wheel lock and installer target CPython 3.11.
      pkgs.python311
      # Isolated window captures use real input, screenshots and clipboard.
      pkgs.xvfb-run
      pkgs.dbus
      pkgs.xdotool
      pkgs.xclip
      pkgs.imagemagick
      # GPUI gallery marker and click localization.
      pkgs.tesseract
      pkgs.mesa
      pkgs.dejavu_fonts
      # Bot sandbox: shell commands run under bubblewrap (the sandbox tests need bwrap).
      pkgs.bubblewrap
    ]
    ++ nativeTools;
    buildInputs = libraries ++ gpuiLibraries;
    LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath gpuiLibraries;
    KANTO_CAPTURE_VULKAN_ICD = "${pkgs.mesa}/share/vulkan/icd.d/lvp_icd.x86_64.json";
    LIBCLANG_PATH = "${pkgs.libclang.lib}/lib";
    # GCC's COLLECT_GCC_OPTIONS has a single-variable limit that large native
    # library closures exceed. Clang has no such limit.
    CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER = "${pkgs.clang}/bin/clang";
    TAILWIND = "${tailwind}/bin/tailwindcss";
    KANTO_DX = "${dx}/bin/dx";
  };
  # The linux shell plus the glibc 2.31 compat toolchain for both release
  # targets (agentfox/compat/shell.nix): what the Linux packages build in.
  linux-compat = linux.overrideAttrs (_: import ./agentfox/compat/shell.nix { inherit pkgs compat; });
  web = pkgs.mkShell {
    packages = [
      rust
      dx
      tailwind
    ]
    ++ nativeTools;
    buildInputs = [
      pkgs.openssl
      pkgs.zlib
    ];
    LIBCLANG_PATH = "${pkgs.libclang.lib}/lib";
    TAILWIND = "${tailwind}/bin/tailwindcss";
    KANTO_DX = "${dx}/bin/dx";
  };
  flutter = pkgs.mkShell ((androidEnv flutterSdk) // {
    packages = [
      androidRust
      pkgs.flutter
      pkgs.flutter_rust_bridge_codegen
      # The codegen expands macros with cargo-expand; the shell provides it so
      # the codegen does not compile it on every run.
      pkgs.cargo-expand
      flutterSdk
      pkgs.jdk21
    ]
    ++ nativeTools;
    buildInputs = [
      pkgs.openssl
      pkgs.zlib
    ];
    LIBCLANG_PATH = "${pkgs.libclang.lib}/lib";
  });
}
