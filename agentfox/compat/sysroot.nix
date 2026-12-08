# Debian bullseye for one architecture, from the pinned .debs in debian/<arch>.json
# (pin.py). root is every package unpacked plus an index of which package each
# file came from (runtime.nix uses it for licences and runtime-dependencies.txt);
# sysroot is the part a compiler reads, as Mozilla's build-sysroot.sh keeps it, of
# the packages pinned for building. The runtime-only ones ("sysroot": false: the
# browser's Mesa fallback) are in root alone, so they never reach a compiler or a
# linker and adding them changes no build.
{ pkgs, arch }:
let
  inherit (pkgs) lib;
  pins = lib.importJSON (./debian + "/${arch.debian}.json");
  deb =
    pin:
    pkgs.fetchurl {
      # Debian versions may hold ':' and '~', which store names cannot.
      name = lib.strings.sanitizeDerivationName "${pin.package}_${pin.version}_${pin.architecture}.deb";
      inherit (pin) urls sha256;
    };
  unpack =
    name: packages:
    let
      list = pkgs.writeText "${name}.tsv" (
        lib.concatMapStrings (
          pin:
          lib.concatStringsSep "\t" [
            "${deb pin}"
            pin.package
            pin.version
            pin.source
            pin.source_version
            (builtins.head pin.urls)
          ]
          + "\n"
        ) packages
      );
    in
    pkgs.runCommand "${name}-root" { nativeBuildInputs = [ pkgs.dpkg ]; } ''
      mkdir -p $out/root $out/index
      while IFS=$'\t' read -r file package version source source_version url; do
        dpkg-deb --extract "$file" $out/root
        # path, package, version, source package, source version, .deb URL
        dpkg-deb --fsys-tarfile "$file" | tar -t | sed -n 's|^\./|/|p' | grep -v '/$' \
          | awk -v OFS='\t' -v p="$package" -v v="$version" -v s="$source" -v sv="$source_version" -v u="$url" \
              '{ print $0, p, v, s, sv, u }' >> $out/index/files.tsv
      done < ${list}
      cp ${list} $out/index/packages.tsv
      # Absolute symlinks would point into the builder's own root. Make them relative,
      # as build-sysroot.sh does.
      cd $out/root
      find . -type l -lname '/*' | while read -r link; do
        dir=$(dirname "''${link#./}")
        ln -sfn "$(realpath -m -s --relative-to="/$dir" "$(readlink "$link")")" "$link"
      done
    '';
  buildRoot = unpack "bullseye-${arch.debian}" (lib.filter (pin: pin.sysroot or true) pins.packages);
  root = unpack "bullseye-${arch.debian}-runtime" pins.packages;
  sysroot = pkgs.runCommand "bullseye-${arch.debian}-sysroot" { } ''
    cd ${buildRoot}/root
    for dir in lib lib64 usr/lib usr/include usr/share/pkgconfig; do
      [[ -e $dir ]] || continue
      mkdir -p "$out/$(dirname "$dir")"
      cp -a "$dir" "$out/$dir"
    done
    chmod -R u+w $out
    # Nothing a compiler or linker reads.
    rm -rf $out/usr/lib/${arch.triple}/{gconv,perl,perl5,perl-base,dri,gdk-pixbuf-2.0,gtk-3.0,gio,girepository-1.0} \
      $out/usr/lib/{python3,python3.9,mime,udev,systemd,tmpfiles.d,sysusers.d,X11,locale} \
      $out/lib/{systemd,udev}
  '';
in
{
  inherit root sysroot;
}
