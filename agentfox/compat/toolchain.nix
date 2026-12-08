# The compiler drivers for one architecture: clang 21 and lld from the pinned
# nixpkgs, pointed at the compat sysroot. Every tool reads COMPAT_SYSROOT, so the
# same toolchain serves Debian's sysroot and the layered ones in native.nix.
#
#   COMPAT_SYSROOT   the sysroot (required; the compat shells and native.nix set it)
#   COMPAT_RPATH     RUNPATH for every program and library linked, e.g. '$ORIGIN'
#   COMPAT_RUNNABLE  colon-separated globs of output names linked to run on this
#                    builder instead (cargo build scripts, protoc): they run on
#                    nixpkgs' glibc (its ld.so and libc first, then the sysroot's
#                    other libraries), so they need no /lib64/ld-linux-x86-64.so.2
#                    (NixOS, the Nix sandbox) and can load nixpkgs' libraries, such
#                    as the libclang bindgen opens, which glibc 2.31 cannot. x86_64 only.
#
# -ffile-prefix-map turns sysroot and compiler header paths in __FILE__ (libstdc++
# and glibc asserts) into /usr/... so no output names /nix/store.
{ pkgs, arch }:
let
  inherit (pkgs) lib;
  llvm = pkgs.llvmPackages_21;
  clang = llvm.clang-unwrapped;
  resourceDir = "${clang.lib}/lib/clang/${lib.versions.major clang.version}";
  bash = "${pkgs.bash}/bin/bash";
  t = arch.triple;
  runnable = lib.optionalString arch.runsHere ''
    if ((link && !shared)) && [[ -n $output ]]; then
      IFS=: read -ra patterns <<< "''${COMPAT_RUNNABLE:-}"
      for pattern in "''${patterns[@]}"; do
        # shellcheck disable=SC2053 # the pattern is a glob on purpose
        if [[ -n $pattern && ''${output##*/} == $pattern ]]; then
          args+=("-Wl,--dynamic-linker=${pkgs.glibc}/lib/${baseNameOf arch.loader}" "-Wl,-rpath,${pkgs.glibc}/lib:$sysroot/lib/${t}:$sysroot/usr/lib/${t}")
          runs_here=1
          break
        fi
      done
    fi
  '';
  driver = program: ''
    #!${bash}
    # ${t} ${program}: clang against the compat sysroot (glibc 2.31). See toolchain.nix.
    set -u
    sysroot=''${COMPAT_SYSROOT:?set COMPAT_SYSROOT to a compat sysroot}
    link=1 shared=0 static=0 output= previous= runs_here=0 use_ld=0
    kept=()
    for arg in "$@"; do
      [[ $previous == -o ]] && output=$arg
      case $arg in
        -c | -S | -E | -M | -MM | -fsyntax-only) link=0 ;;
        -shared) shared=1 ;;
        -static | -static-pie | -r) static=1 ;;
        -fuse-ld=*) use_ld=1 ;;
        -o?*) output=''${arg#-o} ;;
      esac
      # rustc's own linker folder (lib/rustlib/<target>/bin/gcc-ld, its rust-lld) is left
      # out, so -fuse-ld=lld finds this toolchain's lld. rust-overlay's rust-lld goes
      # through nixpkgs' linker wrapper: no program interpreter, and RUNPATH entries
      # for $out/lib and every -L folder (/nix/store, the checkout).
      if [[ $arg == -B*/lib/rustlib/*/bin/gcc-ld ]]; then
        previous=$arg
        continue
      fi
      if [[ $previous == -B && $arg == */lib/rustlib/*/bin/gcc-ld ]]; then
        unset 'kept[-1]'
        previous=$arg
        continue
      fi
      previous=$arg
      kept+=("$arg")
    done
    args=(--target=${t} --sysroot="$sysroot" -Qunused-arguments
      -ffile-prefix-map="$sysroot"= -ffile-prefix-map=${resourceDir}=/usr/lib/clang)
    last=()
    if ((link)); then
      if ((use_ld)); then
        # A caller that names its linker finds it through -B, its own -B first:
        # Firefox's relrhack puts its ld.lld in front (-B objdir/build/unix/elfhack)
        # and keeps DT_RELR, which needs glibc 2.36, out of the engine's libraries.
        # --ld-path would bypass it.
        last+=(-B${llvm.lld}/bin)
      else
        args+=(--ld-path=${llvm.lld}/bin/ld.lld)
      fi
      ${runnable}
      if ((!runs_here)); then
        # nixpkgs' clang leaves the program interpreter to its cc-wrapper (purity.patch),
        # so programs name the standard one here; a caller's own comes later and wins.
        if ((!shared && !static)); then
          args+=("-Wl,--dynamic-linker=${arch.loader}")
        fi
        if [[ -n ''${COMPAT_RPATH:-} ]]; then
          args+=("-Wl,-rpath,$COMPAT_RPATH")
        fi
      fi
    fi
    exec ${clang}/bin/${program} "''${args[@]}" "''${kept[@]}" "''${last[@]}"
  '';
  pkgConfig = ''
    #!${bash}
    # pkg-config for the compat sysroot: Debian's .pc files and Kanto's own native
    # libraries (installed into the layered sysroot with prefix /usr).
    sysroot=''${COMPAT_SYSROOT:?set COMPAT_SYSROOT to a compat sysroot}
    export PKG_CONFIG_SYSROOT_DIR=$sysroot
    export PKG_CONFIG_LIBDIR=$sysroot/usr/lib/${t}/pkgconfig:$sysroot/usr/lib/pkgconfig:$sysroot/usr/share/pkgconfig
    unset PKG_CONFIG_PATH
    exec ${pkgs.pkgconf-unwrapped}/bin/pkgconf "$@"
  '';
  # Meson cross file on stdout. x86_64 runs its programs through the sysroot's ld.so.
  mesonCross = ''
    #!${bash}
    sysroot=''${COMPAT_SYSROOT:?set COMPAT_SYSROOT to a compat sysroot}
    cat <<EOF
    [binaries]
    c = '${t}-clang'
    cpp = '${t}-clang++'
    ar = 'llvm-ar'
    nm = 'llvm-nm'
    ranlib = 'llvm-ranlib'
    strip = 'llvm-strip'
    objcopy = 'llvm-objcopy'
    pkg-config = '${t}-pkg-config'
    ${lib.optionalString arch.runsHere "exe_wrapper = ['$sysroot${arch.loader}', '--library-path', '$sysroot/lib/${t}:$sysroot/usr/lib/${t}']"}

    [properties]
    sys_root = '$sysroot'

    [host_machine]
    system = 'linux'
    cpu_family = '${arch.name}'
    cpu = '${arch.name}'
    endian = 'little'
    EOF
  '';
  # CMake toolchain file on stdout. On x86_64 CMake builds as for the builder itself
  # (no CMAKE_SYSTEM_NAME), so its try_run and build-time tools run (COMPAT_RUNNABLE).
  cmakeToolchain = ''
    #!${bash}
    sysroot=''${COMPAT_SYSROOT:?set COMPAT_SYSROOT to a compat sysroot}
    cat <<EOF
    ${lib.optionalString (!arch.runsHere) "set(CMAKE_SYSTEM_NAME Linux)\nset(CMAKE_SYSTEM_PROCESSOR ${arch.name})"}
    set(CMAKE_SYSROOT "$sysroot")
    set(CMAKE_C_COMPILER "${placeholder "out"}/bin/${t}-clang")
    set(CMAKE_CXX_COMPILER "${placeholder "out"}/bin/${t}-clang++")
    set(CMAKE_ASM_COMPILER "${placeholder "out"}/bin/${t}-clang")
    set(CMAKE_AR "${llvm.llvm}/bin/llvm-ar")
    set(CMAKE_RANLIB "${llvm.llvm}/bin/llvm-ranlib")
    set(CMAKE_NM "${llvm.llvm}/bin/llvm-nm")
    set(CMAKE_STRIP "${llvm.llvm}/bin/llvm-strip")
    set(CMAKE_OBJCOPY "${llvm.llvm}/bin/llvm-objcopy")
    set(CMAKE_FIND_ROOT_PATH "$sysroot")
    set(CMAKE_FIND_ROOT_PATH_MODE_PROGRAM NEVER)
    set(CMAKE_FIND_ROOT_PATH_MODE_LIBRARY ONLY)
    set(CMAKE_FIND_ROOT_PATH_MODE_INCLUDE ONLY)
    set(CMAKE_FIND_ROOT_PATH_MODE_PACKAGE ONLY)
    set(ENV{PKG_CONFIG} "${placeholder "out"}/bin/${t}-pkg-config")
    EOF
  '';
in
pkgs.runCommand "compat-toolchain-${arch.name}"
  {
    passAsFile = [
      "clangDriver"
      "clangxxDriver"
      "pkgConfig"
      "mesonCross"
      "cmakeToolchain"
    ];
    clangDriver = driver "clang";
    clangxxDriver = driver "clang++";
    inherit pkgConfig mesonCross cmakeToolchain;
    passthru = {
      inherit llvm clang;
      cc = "${t}-clang";
      cxx = "${t}-clang++";
    };
  }
  ''
    mkdir -p $out/bin
    install -m755 $clangDriverPath $out/bin/${t}-clang
    install -m755 $clangxxDriverPath $out/bin/${t}-clang++
    install -m755 $pkgConfigPath $out/bin/${t}-pkg-config
    install -m755 $mesonCrossPath $out/bin/compat-meson-cross
    install -m755 $cmakeToolchainPath $out/bin/compat-cmake-toolchain
    for tool in llvm-ar llvm-nm llvm-ranlib llvm-strip llvm-objcopy llvm-readelf llvm-objdump; do
      ln -s ${llvm.llvm}/bin/$tool $out/bin/$tool
    done
    ln -s ${llvm.lld}/bin/ld.lld $out/bin/ld.lld
  ''
