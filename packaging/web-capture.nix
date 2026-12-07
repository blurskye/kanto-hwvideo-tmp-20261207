# Test only: the browser the web screenshot harness drives to look at Kanto's own
# web app. It is never part of a package. Build with nix build --file.
let
  pkgs = import ./nixpkgs.nix;
in
pkgs.runCommand "kanto-web-capture" { meta.platforms = [ "x86_64-linux" ]; } ''
  mkdir -p "$out/bin" "$out/driver"
  ln -s ${pkgs.chromium}/bin/chromium "$out/bin/chromium"
  ln -s ${pkgs.nodejs_24}/bin/node "$out/driver/node"
  ln -s ${pkgs.playwright-driver} "$out/driver/package"
''
