# The native libraries and programs Kanto builds itself for one architecture, on
# the compat toolchain. Each installs with prefix /usr into $out; "layer" lays
# them over the Debian sysroot so the next ones (and Kanto's Rust code) find them
# through pkg-config. Sources are the pinned nixpkgs' own (same versions, same
# hashes); only the build is ours. Each installs its licence texts into
# usr/share/licenses/<pname>/ (runtime.nix ships them).
#
# Static or shared: libraries a GPU driver also loads (libdrm, libva, wayland
# client) and libraries GTK links (xkbcommon, wayland) stay shared; permissive
# libraries with one user here are static in it: OpenH264 in kanto-ffmpeg's
# libavcodec, wlroots/pixman/xkbcommon/wayland-server/libffi in cage.
{
  pkgs,
  arch,
  toolchain,
  sysroot,
}:
let
  inherit (pkgs) lib;
  t = arch.triple;
  x86 = arch.name == "x86_64";
  layer =
    name: parts:
    pkgs.symlinkJoin {
      name = "compat-sysroot-${name}-${arch.name}";
      # The first path wins where two hold the same file: ours over Debian's.
      paths = parts;
      # pkgconf follows a .pc symlink and counts a package whose real file is
      # outside the sysroot as not in it, which made its ${pc_sysrootdir} paths
      # come out with the sysroot twice (wlroots: wayland-protocols' pkgdatadir).
      # Copies keep every .pc file inside the layer that holds it.
      postBuild = ''
        find $out/usr -path '*/pkgconfig/*.pc' -type l | while read -r pc; do
          cp --remove-destination "$(readlink -f "$pc")" "$pc"
        done
      '';
    };
  # Programs these builds run on the builder itself, found by pkg-config there.
  nativePkgConfigPath = lib.concatMapStringsSep ":" (p: "${lib.getDev p}/lib/pkgconfig:${lib.getDev p}/share/pkgconfig") [
    pkgs.wayland-scanner
  ];
  base =
    {
      pname,
      sysroot,
      licenseFiles,
      nativeBuildInputs ? [ ],
      ...
    }@args:
    pkgs.stdenv.mkDerivation (
      builtins.removeAttrs args [ "licenseFiles" ]
      // {
        nativeBuildInputs = [ toolchain ] ++ nativeBuildInputs;
        COMPAT_SYSROOT = sysroot;
        COMPAT_RPATH = args.COMPAT_RPATH or "$ORIGIN";
        # The toolchain's clang is not Nix's cc wrapper: Nix's hardening and
        # fixup (patchelf, strip) do not apply. runtime.nix strips with llvm-strip.
        dontFixup = true;
        postInstall = (args.postInstall or "") + ''
          install -Dm644 -t $out/usr/share/licenses/${pname} ${lib.escapeShellArgs licenseFiles}
        '';
      }
    );
  meson =
    {
      mesonOptions,
      nativeBuildInputs ? [ ],
      ...
    }@args:
    base (
      builtins.removeAttrs args [ "mesonOptions" ]
      // {
        nativeBuildInputs = [
          pkgs.meson
          pkgs.ninja
        ]
        ++ nativeBuildInputs;
        dontUseMesonConfigure = true;
        dontUseNinjaBuild = true;
        dontUseNinjaInstall = true;
        configurePhase = ''
          runHook preConfigure
          compat-meson-cross > cross.ini
          printf "[binaries]\npkg-config = '%s'\n" ${pkgs.pkgconf-unwrapped}/bin/pkgconf > native.ini
          meson setup build --cross-file cross.ini --native-file native.ini \
            --prefix=/usr --libdir=lib/${t} --sysconfdir=/etc --localstatedir=/var \
            --buildtype=release --wrap-mode=nodownload \
            -Dbuild.pkg_config_path=${nativePkgConfigPath} \
            ${lib.escapeShellArgs mesonOptions}
          runHook postConfigure
        '';
        buildPhase = ''
          runHook preBuild
          ninja -C build -j"$NIX_BUILD_CORES"
          runHook postBuild
        '';
        installPhase = ''
          runHook preInstall
          DESTDIR=$out ninja -C build install
          runHook postInstall
        '';
      }
    );

  libdrm = meson {
    pname = "libdrm";
    inherit (pkgs.libdrm) version src;
    inherit sysroot;
    nativeBuildInputs = [ pkgs.python3 ];
    # libdrm has no licence file; its MIT notice heads every source file.
    preInstall = ''
      sed -n '/Copyright 1999 Precision Insight/,/DEALINGS IN THE SOFTWARE/p' xf86drm.c > COPYING
      test -s COPYING
    '';
    licenseFiles = [ "COPYING" ];
    mesonOptions = [
      "-Ddefault_library=shared"
      "-Dintel=disabled"
      "-Dradeon=disabled"
      "-Damdgpu=disabled"
      "-Dnouveau=disabled"
      "-Dvmwgfx=disabled"
      "-Domap=disabled"
      "-Dexynos=disabled"
      "-Dfreedreno=disabled"
      "-Dtegra=disabled"
      "-Dvc4=disabled"
      "-Detnaviv=disabled"
      "-Dcairo-tests=disabled"
      "-Dman-pages=disabled"
      "-Dvalgrind=disabled"
      "-Dtests=false"
      "-Dinstall-test-programs=false"
      "-Dudev=false"
    ];
  };

  # libwayland-client/-cursor/-egl shared (GTK, the desktop app, newer-wins),
  # libwayland-server static (cage).
  wayland = meson {
    pname = "wayland";
    inherit (pkgs.wayland) version src;
    inherit sysroot;
    nativeBuildInputs = [ pkgs.wayland-scanner ];
    licenseFiles = [ "COPYING" ];
    mesonOptions = [
      "-Ddefault_library=both"
      "-Dlibraries=true"
      "-Dscanner=false"
      "-Dtests=false"
      "-Ddocumentation=false"
      "-Ddtd_validation=false"
    ];
  };

  # Data only: the protocol XML files wlroots generates its code from.
  waylandProtocols = meson {
    pname = "wayland-protocols";
    inherit (pkgs.wayland-protocols) version src;
    inherit sysroot;
    nativeBuildInputs = [ pkgs.wayland-scanner ];
    licenseFiles = [ "COPYING" ];
    mesonOptions = [ "-Dtests=false" ];
  };

  pixman = meson {
    pname = "pixman";
    inherit (pkgs.pixman) version src;
    inherit sysroot;
    licenseFiles = [ "COPYING" ];
    mesonOptions = [
      "-Ddefault_library=static"
      "-Dtests=disabled"
      "-Ddemos=disabled"
      "-Dgtk=disabled"
      "-Dlibpng=disabled"
      "-Dopenmp=disabled"
    ];
  };

  # Shared for GTK and the desktop app (Debian's GTK links libxkbcommon.so.0; ours
  # is newer and keeps its ABI), static for cage. Data paths are the usual
  # system ones; the browser session sets XKB_CONFIG_ROOT to share/xkb.
  xkbcommon = meson {
    pname = "libxkbcommon";
    inherit (pkgs.libxkbcommon) version src;
    sysroot = layer "xkbcommon-deps" [ sysroot ];
    nativeBuildInputs = [
      pkgs.bison
      pkgs.python3
    ];
    postPatch = ''
      substituteInPlace scripts/map-to-def --replace-fail '#!/usr/bin/env python' '#!${pkgs.python3}/bin/python3'
      # The xkeyboard-config paths pkg-config gives are the sysroot's (/nix/store),
      # so the library would name this builder; the system paths are set below.
      substituteInPlace meson.build \
        --replace-fail "dependency(f'xkeyboard-config@v@', required: false)" "dependency('kanto-none', required: false)" \
        --replace-fail "dependency(f'xkeyboard-config-@v@', required: false)" "dependency('kanto-none', required: false)" \
        --replace-fail "dependency('xkeyboard-config', required: false)" "dependency('kanto-none', required: false)"
    '';
    licenseFiles = [ "LICENSE" ];
    mesonOptions = [
      "-Ddefault_library=both"
      "-Dxkb-config-root=/usr/share/X11/xkb"
      "-Dxkb-config-extra-path=/etc/xkb"
      "-Dx-locale-root=/usr/share/X11/locale"
      "-Denable-tools=false"
      "-Denable-x11=true"
      "-Denable-wayland=false"
      "-Denable-docs=false"
      "-Denable-xkbregistry=false"
      "-Denable-bash-completion=false"
    ];
  };

  # Static only: linked into kanto-ffmpeg's libavcodec, its one user (C/C++ code;
  # Kanto's Rust code builds OpenH264 itself through the openh264 crate).
  openh264 = base {
    pname = "openh264";
    inherit (pkgs.openh264) version src;
    inherit sysroot;
    nativeBuildInputs = lib.optional x86 pkgs.nasm;
    dontConfigure = true;
    makeFlags = [
      "OS=linux"
      "ARCH=${if x86 then "x86_64" else "aarch64"}"
      "CC=${t}-clang"
      "CXX=${t}-clang++"
      "AR=llvm-ar"
      "PREFIX=/usr"
      "LIBDIR_NAME=lib/${t}"
      "BUILDTYPE=Release"
    ];
    buildFlags = [ "libopenh264.a" ];
    licenseFiles = [ "LICENSE" ];
    installTargets = [ "install-static" ];
    installFlags = [ "DESTDIR=$(out)" ];
  };

  stage1 = layer "stage1" [
    libdrm
    wayland
    waylandProtocols
    xkbcommon
    pixman
    openh264
    sysroot
  ];

  # DRM only: devices open on a render node (FFmpeg's hwcontext, the desktop app).
  libva = meson {
    pname = "libva";
    inherit (pkgs.libva) version src;
    sysroot = stage1;
    licenseFiles = [ "COPYING" ];
    mesonOptions = [
      "-Ddefault_library=shared"
      "-Ddisable_drm=false"
      "-Dwith_x11=no"
      "-Dwith_glx=no"
      "-Dwith_wayland=no"
      "-Dwith_win32=no"
      "-Denable_docs=false"
      # Searched in order (va.c splits on ':'): Debian/Ubuntu, Fedora/Arch, then
      # NixOS. LIBVA_DRIVERS_PATH from the daemon still comes first.
      "-Ddriverdir=/usr/lib/${t}/dri:/usr/lib64/dri:/usr/lib/dri:/usr/local/lib/dri:/run/opengl-driver/lib/dri"
    ];
  };

  # wlroots 0.20 needs EGL headers from 2021-06-04 or later and gbm >= 21.1. Debian
  # bullseye has neither (libglvnd 1.3.2, Mesa 20.3.5), so cage builds against
  # libglvnd 1.7.0's Khronos headers, Mesa's gbm.h and a link-only libgbm.so stub.
  # At run time the computer's own libEGL/libGLESv2/libgbm (its GPU driver) load.
  glHeaders = pkgs.runCommand "compat-gl-headers-${arch.name}" { nativeBuildInputs = [ toolchain ]; } ''
    mkdir -p $out/usr/include $out/usr/lib/${t}/pkgconfig glvnd mesa
    # SOURCE FOLDER PATH PATTERN: PATH of SOURCE, an unpacked tree (fetchFromGitLab) or a
    # tarball (PATTERN picks it), into FOLDER.
    take() {
      if [ -d "$1" ]; then
        mkdir -p "$2/$(dirname "$3")"
        cp -r --no-preserve=mode "$1/$3" "$2/$3"
      else
        tar -xf "$1" -C "$2" --strip-components=1 --wildcards "$4"
      fi
    }
    take ${pkgs.libglvnd.src} glvnd include '*/include/*'
    cp -r glvnd/include/EGL glvnd/include/KHR glvnd/include/GLES2 glvnd/include/GLES3 $out/usr/include/
    take ${pkgs.mesa.src} mesa src/gbm/main/gbm.h '*/src/gbm/main/gbm.h'
    install -m644 mesa/src/gbm/main/gbm.h $out/usr/include/gbm.h
    grep -oE '^gbm_[a-z0-9_]+\(' mesa/src/gbm/main/gbm.h | tr -d '(' | sort -u | sed 's/.*/void &(void) {}/' > gbm-stub.c
    test -s gbm-stub.c
    COMPAT_SYSROOT=${sysroot} ${t}-clang -shared -fPIC -nostdlib -Wl,-soname,libgbm.so.1 -o $out/usr/lib/${t}/libgbm.so gbm-stub.c
    cat > $out/usr/lib/${t}/pkgconfig/gbm.pc <<EOF
    prefix=/usr
    libdir=\''${prefix}/lib/${t}
    includedir=\''${prefix}/include

    Name: gbm
    Description: Mesa gbm headers and a link stub; the computer's libgbm.so.1 runs
    Version: ${pkgs.mesa.version}
    Libs: -L\''${libdir} -lgbm
    Cflags: -I\''${includedir}
    EOF
  '';

  stage2 = layer "stage2" [
    glHeaders
    libva
    stage1
  ];

  # Headless backend only (always built), plus the Wayland backend wlroots always
  # builds; GLES2 and Pixman renderers, gbm allocator. No session, libinput, DRM,
  # X11 or Xwayland, so no libseat, udev, libinput or hwdata.
  wlroots = meson {
    pname = "wlroots";
    inherit (pkgs.wlroots_0_20) version src;
    sysroot = stage2;
    nativeBuildInputs = [ pkgs.wayland-scanner ];
    licenseFiles = [ "LICENSE" ];
    mesonOptions = [
      "-Ddefault_library=static"
      "-Dxwayland=disabled"
      "-Dxcb-errors=disabled"
      "-Dexamples=false"
      "-Drenderers=gles2"
      "-Dbackends=[]"
      "-Dallocators=gbm"
      "-Dsession=disabled"
      "-Dcolor-management=disabled"
      "-Dlibliftoff=disabled"
    ];
  };

  # One binary: wlroots, wayland-server, xkbcommon, pixman and libffi static.
  # NEEDED: libdrm.so.2 (browser/lib/newer-wins), libEGL.so.1, libGLESv2.so.2,
  # libgbm.so.1 (the computer's), libc family. Linked lazily (no -z now), so on
  # Mesa older than 21.1 it still starts; Kanto then picks the Pixman renderer.
  cage = meson {
    pname = "cage";
    inherit (pkgs.cage) version src;
    sysroot = layer "stage3" [
      wlroots
      stage2
    ];
    nativeBuildInputs = [ pkgs.wayland-scanner ];
    COMPAT_RPATH = "$ORIGIN/lib";
    licenseFiles = [ "LICENSE" ];
    # This wlroots has no session and no DRM backend, so it installs neither header.
    # cage uses the DRM lease only under WLR_HAS_DRM_BACKEND, and the session only to
    # switch VTs, which the browser's headless cage never does.
    postPatch = ''
      substituteInPlace server.h --replace-fail '#include <wlr/types/wlr_drm_lease_v1.h>' \
        '#if WLR_HAS_DRM_BACKEND
      #include <wlr/types/wlr_drm_lease_v1.h>
      #endif'
      substituteInPlace seat.c \
        --replace-fail '#include <wlr/backend/session.h>' '#include <wlr/config.h>
      #if WLR_HAS_SESSION
      #include <wlr/backend/session.h>
      #endif' \
        --replace-fail 'wlr_session_change_vt(server->session, vt);' '#if WLR_HAS_SESSION
      wlr_session_change_vt(server->session, vt);
      #else
      (void)vt;
      #endif'
    '';
    mesonOptions = [
      "-Dman-pages=disabled"
      "-Dprefer_static=true"
    ];
  };

  # LGPL-2.1-or-later only. Components: ZC6 plus lanes D and E, plus what Firefox's
  # dom/media/platforms/ffmpeg asks the system FFmpeg for (H.264, HEVC, AAC; VP8,
  # VP9 and AV1 go to the engine's own ffvpx unless decoded on VA-API).
  ffmpeg = base {
    pname = "kanto-ffmpeg";
    inherit (pkgs.ffmpeg_8-headless) version src;
    sysroot = stage2;
    nativeBuildInputs = [ pkgs.perl ] ++ lib.optional x86 pkgs.nasm;
    licenseFiles = [
      "COPYING.LGPLv2.1"
      "LICENSE.md"
    ];
    configurePhase = ''
      runHook preConfigure
      ./configure \
        --prefix=/usr --libdir=/usr/lib/${t} --shlibdir=/usr/lib/${t} --incdir=/usr/include \
        --enable-cross-compile --target-os=linux --arch=${arch.name} \
        --cc=${t}-clang --cxx=${t}-clang++ --ar=llvm-ar --nm=llvm-nm --ranlib=llvm-ranlib --strip=llvm-strip \
        --pkg-config=${t}-pkg-config --pkg-config-flags=--static --host-cc=cc \
        --disable-gpl --disable-nonfree \
        --enable-shared --disable-static --enable-pic --enable-pthreads \
        --disable-programs --disable-doc --disable-debug \
        --disable-autodetect --disable-everything \
        --disable-avdevice --disable-avformat --disable-avfilter --disable-swscale --disable-swresample \
        --disable-network \
        --enable-vaapi --enable-libopenh264 \
        --enable-decoder=h264,hevc,aac,vp8,vp9,av1 \
        --enable-hwaccel=h264_vaapi,hevc_vaapi,vp8_vaapi,vp9_vaapi,av1_vaapi \
        --enable-encoder=h264_vaapi,libopenh264 \
        --enable-parser=h264,hevc,aac,vp8,vp9,av1
      # Fail here, not in the field, if configure dropped a component.
      for define in H264_DECODER HEVC_DECODER AAC_DECODER VP8_DECODER VP9_DECODER AV1_DECODER \
          H264_VAAPI_HWACCEL HEVC_VAAPI_HWACCEL VP8_VAAPI_HWACCEL VP9_VAAPI_HWACCEL AV1_VAAPI_HWACCEL \
          H264_VAAPI_ENCODER LIBOPENH264_ENCODER H264_PARSER HEVC_PARSER AAC_PARSER VP8_PARSER VP9_PARSER AV1_PARSER; do
        grep -q "^#define CONFIG_$define 1$" config_components.h || { echo "kanto-ffmpeg: $define is off" >&2; exit 1; }
      done
      for define in VAAPI VAAPI_DRM; do
        grep -q "^#define HAVE_$define 1$\|^#define CONFIG_$define 1$" config.h || { echo "kanto-ffmpeg: $define is off" >&2; exit 1; }
      done
      ! grep -q '^#define CONFIG_GPL 1$' config.h
      runHook postConfigure
    '';
    enableParallelBuilding = true;
    installFlags = [ "DESTDIR=$(out)" ];
  };

  # The desktop app's Vulkan loader (lane D: blade dlopens libvulkan.so.1). ICDs
  # stay the computer's own.
  vulkanHeaders = pkgs.runCommand "compat-vulkan-headers" { } ''
    mkdir -p $out/usr
    cp -r ${pkgs.vulkan-headers}/include ${pkgs.vulkan-headers}/share $out/usr/
  '';
  vulkanLoader = base {
    pname = "vulkan-loader";
    inherit (pkgs.vulkan-loader) version src;
    sysroot = layer "vulkan-deps" [
      vulkanHeaders
      stage1
    ];
    nativeBuildInputs = [
      pkgs.cmake
      pkgs.ninja
      pkgs.python3
    ];
    # asm_offset runs during the build and writes gen_defines.asm (x86_64 builds
    # as for this builder; the aarch64 cross build parses the assembly instead).
    COMPAT_RUNNABLE = "cmTC_*:asm_offset";
    licenseFiles = [ "LICENSE.txt" ];
    configurePhase = ''
      runHook preConfigure
      compat-cmake-toolchain > toolchain.cmake
      cmake -S . -B build -G Ninja -DCMAKE_TOOLCHAIN_FILE=$PWD/toolchain.cmake \
        -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX=/usr -DCMAKE_INSTALL_LIBDIR=lib/${t} \
        -DCMAKE_INSTALL_SYSCONFDIR=/etc -DCMAKE_INSTALL_DATADIR=share \
        -DBUILD_TESTS=OFF -DUPDATE_DEPS=OFF -DENABLE_WERROR=OFF \
        -DBUILD_WSI_XCB_SUPPORT=ON -DBUILD_WSI_XLIB_SUPPORT=ON -DBUILD_WSI_WAYLAND_SUPPORT=ON \
        -DBUILD_WSI_DIRECTFB_SUPPORT=OFF
      runHook postConfigure
    '';
    buildPhase = ''
      runHook preBuild
      ninja -C build -j"$NIX_BUILD_CORES"
      runHook postBuild
    '';
    installPhase = ''
      runHook preInstall
      DESTDIR=$out ninja -C build install
      runHook postInstall
    '';
  };
in
{
  inherit
    libdrm
    libva
    wayland
    xkbcommon
    pixman
    openh264
    wlroots
    ffmpeg
    cage
    vulkanLoader
    ;
  # What Kanto's own C and Rust code builds against (the linux-compat shell, the
  # engine): Debian plus every library above.
  sysroot = layer "full" [
    ffmpeg
    vulkanHeaders
    vulkanLoader
    stage2
  ];
}
