# ONNX Runtime for one architecture: Microsoft's release build (glibc 2.28,
# GLIBCXX 3.4.22, CXXABI 1.3.11: inside the compat floor), for the daemon alone
# (ort crate, ORT_LIB_PATH=<this>/lib; its LICENSE is one folder up, as in
# Microsoft's archive). The engine is built without ONNX Runtime (engine/mozconfig:
# its machine-learning features are off). Only libonnxruntime is used;
# libonnxruntime_providers_shared (execution providers) is not shipped.
{ pkgs, arch }:
let
  version = "1.32.0";
  release =
    {
      x86_64 = {
        name = "x64";
        hash = "sha256-uxabfjdHMXMNKuQG+znee+SzFfQTqRMu/oliYcMbtQM=";
      };
      aarch64 = {
        name = "aarch64";
        hash = "sha256-gaRiUd2Q2kEi9LnOtEM/g2+8ee4e3f/KfAkDOvgaGTk=";
      };
    }
    .${arch.name};
in
pkgs.stdenvNoCC.mkDerivation {
  pname = "onnxruntime-${arch.name}";
  inherit version;
  src = pkgs.fetchurl {
    url = "https://github.com/microsoft/onnxruntime/releases/download/v${version}/onnxruntime-linux-${release.name}-${version}.tgz";
    inherit (release) hash;
  };
  dontConfigure = true;
  dontBuild = true;
  dontFixup = true;
  installPhase = ''
    mkdir -p $out/lib $out/share/licenses/onnxruntime
    install -m644 lib/libonnxruntime.so.${version} $out/lib/
    ln -s libonnxruntime.so.${version} $out/lib/libonnxruntime.so.1
    ln -s libonnxruntime.so.1 $out/lib/libonnxruntime.so
    install -m644 LICENSE ThirdPartyNotices.txt $out/share/licenses/onnxruntime/
    install -m644 LICENSE ThirdPartyNotices.txt $out/
  '';
}
