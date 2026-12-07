# browser/ (kind "browser": cage, lib/, share/) or the desktop app's lib/ (kind
# "desktop") for one architecture, from Debian's binaries and Kanto's own builds
# (native.nix). runtime/assemble.py lays it out and checks it (runtime/check.py);
# this file says what goes in. The layout, the newer-wins rule and the software GL
# fallback are lane L's contract with the daemon (zc reports L-layout.md,
# L-newer-wins.md, L2.md).
{
  pkgs,
  arch,
  kind,
  native,
  debian,
}:
let
  inherit (pkgs) lib;
  t = arch.triple;
  browser = kind == "browser";
  llvm = pkgs.llvmPackages_21;
  sourceUrl =
    src:
    let
      https = lib.filter (lib.hasPrefix "https://") (if src ? urls && src.urls != null then src.urls else [ ]);
    in
    if https != [ ] then builtins.head https else "${src.gitRepoUrl}#${src.rev}";
  licenseDir = drv: "${drv}/usr/share/licenses/${drv.pname}";
  # One of Kanto's own builds, with the builds linked statically into it.
  own = drv: component: spdx: parts: {
    inherit component spdx;
    inherit (drv) version;
    urls = map (part: sourceUrl part.src) ([ drv ] ++ parts);
    licenses = map licenseDir ([ drv ] ++ parts);
    libdir = "${drv}/usr/lib/${t}";
  };
  agentfoxLicense = pkgs.runCommand "agentfox-license" { } ''
    install -Dm644 ${../LICENSE} $out/agentfox/LICENSE
  '';
  agentfox = {
    component = "agentfox";
    version = "-";
    spdx = "Apache-2.0";
    urls = [ "https://github.com/blurskye/kanto" ];
    licenses = [ "${agentfoxLicense}/agentfox" ];
  };
  cage = own native.cage "cage" "MIT" [
    native.wlroots
    native.pixman
    native.xkbcommon
    native.wayland
  ];
  # Sonames the computer always provides beyond check.EXTERNAL (glibc, and EGL/GL/gbm,
  # which only lib/fallback/ brings, for a computer without any).
  # The engine dlopens the computer's Vulkan loader for its vulkantest probe.
  external = lib.optional browser "libvulkan.so.1";
  config = {
    inherit kind external;
    inherit (arch) triple loader;
    machine = arch.elfMachine;
    debian = "${debian}";
    debianLicenses = lib.importJSON ./debian/licenses.json;
    # Searched before Debian: ours wins where both have a soname.
    ours = [
      (own native.libdrm "libdrm" "MIT" [ ])
      (own native.libva "libva" "MIT" [ ])
      (own native.wayland "wayland" "MIT" [ ])
      (own native.xkbcommon "libxkbcommon" "MIT" [ ])
      # OpenH264 from source, static inside libavcodec: the software H.264 encoder
      # when the GPU has none. Only Cisco's own binaries carry its patent licence.
      (own native.ffmpeg "kanto-ffmpeg with OpenH264 (software H.264 fallback, no Cisco patent licence)"
        "LGPL-2.1-or-later AND BSD-2-Clause"
        [ native.openh264 ]
      )
    ]
    ++ lib.optional (!browser) (own native.vulkanLoader "vulkan-loader" "Apache-2.0" [ ]);
    roots =
      if browser then
        # The engine's NEEDED (stock build, minus the computer's own), the FFmpeg
        # it dlopens for H.264/HEVC/AAC and VA-API, and the PNG loader's libpng.
        [
          "libX11.so.6"
          "libX11-xcb.so.1"
          "libxcb.so.1"
          "libxcb-shm.so.0"
          "libXcomposite.so.1"
          "libXcursor.so.1"
          "libXdamage.so.1"
          "libXext.so.6"
          "libXfixes.so.3"
          "libXi.so.6"
          "libXrandr.so.2"
          "libXrender.so.1"
          "libasound.so.2"
          "libatk-1.0.so.0"
          "libcairo-gobject.so.2"
          "libcairo.so.2"
          "libdbus-1.so.3"
          "libfontconfig.so.1"
          "libfreetype.so.6"
          "libgcc_s.so.1"
          "libgdk-3.so.0"
          "libgdk_pixbuf-2.0.so.0"
          "libgio-2.0.so.0"
          "libglib-2.0.so.0"
          "libgobject-2.0.so.0"
          "libgtk-3.so.0"
          "libpango-1.0.so.0"
          "libpangocairo-1.0.so.0"
          "libstdc++.so.6"
          "libavcodec.so.62"
          "libavutil.so.60"
          "libpng16.so.16"
        ]
      else
        # GPUI and lane D's decode path (blade dlopens libvulkan.so.1).
        [
          "libxkbcommon.so.0"
          "libxkbcommon-x11.so.0"
          "libwayland-client.so.0"
          "libwayland-cursor.so.0"
          "libwayland-egl.so.1"
          "libX11.so.6"
          "libX11-xcb.so.1"
          "libxcb.so.1"
          "libfontconfig.so.1"
          "libfreetype.so.6"
          "libavcodec.so.62"
          "libavutil.so.60"
          "libvulkan.so.1"
          "libasound.so.2"
          # The live browser's sound, on the desktop's PulseAudio or PipeWire server.
          "libpulse.so.0"
          "libpulse-simple.so.0"
          "libgcc_s.so.1"
        ];
    # L-newer-wins.md. Only the ones the closure needs are shipped.
    newerWins = [
      "libstdc++.so.6"
      "libgcc_s.so.1"
      "libdrm.so.2"
      "libva.so.2"
      "libva-drm.so.2"
      "libexpat.so.1"
      "libz.so.1"
      "libzstd.so.1"
      "liblzma.so.5"
      "liblz4.so.1"
      "libffi.so.7"
      "libwayland-client.so.0"
      "libwayland-cursor.so.0"
      "libwayland-egl.so.1"
      "libxcb.so.1"
      "libxcb-render.so.0"
      "libxcb-shm.so.0"
      "libX11.so.6"
      "libX11-xcb.so.1"
      "libXau.so.6"
      "libXdmcp.so.6"
      "libbsd.so.0"
      "libmd.so.0"
      "libXext.so.6"
      "libXfixes.so.3"
      "libsystemd.so.0"
      "libgcrypt.so.20"
      "libgpg-error.so.0"
    ]
    ++ lib.optional (!browser) "libvulkan.so.1";
    # LD_LIBRARY_PATH of a session: newer-wins/ always, lib/ for the browser.
    search = [ "lib/newer-wins" ] ++ lib.optional browser "lib";
    programs = lib.optionals browser [
      (
        cage
        // {
          source = "${native.cage}/usr/bin/cage";
          target = "cage";
          runpath = "$ORIGIN/lib";
          executable = true;
          # wayland-server's libffi, static from Debian's libffi-dev.
          licenses = cage.licenses ++ [ "debian:libffi-dev" ];
        }
      )
      {
        debian = "/usr/lib/${t}/gdk-pixbuf-2.0/2.10.0/loaders/libpixbufloader-png.so";
        target = "lib/gdk-pixbuf/libpixbufloader-png.so";
        runpath = "$ORIGIN/..";
      }
    ];
    # The browser's software GL, for a computer without EGL, GLES or gbm (lane L2):
    # libglvnd's EGL and GLES, Mesa's EGL vendor library and gbm (named by cage's
    # NEEDED and the engine's dlopen; libglvnd opens libEGL_mesa.so.0 by the name in
    # its vendor file), the software DRI driver (llvmpipe) and libglvnd's vendor file.
    # Mesa 20.3's gbm lacks what wlroots 0.20's GPU renderer needs, so cage draws
    # with pixman on it (the daemon picks pixman).
    fallback =
      if browser then
        {
          roots = [
            "libEGL.so.1"
            "libGLESv2.so.2"
            "libgbm.so.1"
            "libEGL_mesa.so.0"
          ];
          files = [
            {
              debian = "/usr/lib/${t}/dri/swrast_dri.so";
              target = "lib/fallback/dri/swrast_dri.so";
              runpath = "$ORIGIN/..:$ORIGIN/../..";
            }
            {
              debian = "/usr/share/glvnd/egl_vendor.d/50_mesa.json";
              target = "share/fallback/egl_vendor.d/50_mesa.json";
            }
          ];
        }
      else
        null;
    data = lib.optionals browser [
      {
        # All of xkeyboard-config: every layout's rules, keycodes, types, compat and
        # symbols, its geometry and the layout registry.
        debian = "/usr/share/X11/xkb";
        target = "share/xkb";
      }
      {
        debian = "/usr/share/fonts/truetype/dejavu";
        target = "share/fonts/dejavu";
      }
      {
        debian = "/usr/share/fonts/truetype/liberation2";
        target = "share/fonts/liberation2";
      }
    ];
    schemas =
      if browser then
        {
          package = "libgtk-3-common";
          target = "share/glib-2.0/schemas";
        }
      else
        null;
    templates = lib.optionals browser (
      map (template: agentfox // template) [
        {
          source = "${./runtime/environment}";
          target = "share/environment";
        }
        {
          source = "${./runtime/fallback-environment}";
          target = "share/fallback/environment";
        }
        {
          source = "${./runtime/fonts.conf.in}";
          target = "share/fontconfig/fonts.conf.in";
        }
        {
          source = "${./runtime/loaders.cache.in}";
          target = "share/gdk-pixbuf/loaders.cache.in";
        }
      ]
    );
    # The row for the file package-browser.sh adds: the driver.
    rows = lib.optionals browser [ (agentfox // { path = "agentfox"; }) ];
    tools = {
      strip = "${llvm.llvm}/bin/llvm-strip";
      patchelf = "${pkgs.patchelf}/bin/patchelf";
      compileSchemas = "${pkgs.glib.dev}/bin/glib-compile-schemas";
    };
  };
in
pkgs.runCommand "kanto-${kind}-runtime-${arch.name}"
  {
    nativeBuildInputs = [ pkgs.python3 ];
    config = builtins.toJSON config;
    passAsFile = [ "config" ];
  }
  ''
    python3 ${./runtime}/assemble.py "$configPath" $out
  ''
