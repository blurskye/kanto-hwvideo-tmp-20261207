{
  description = "AgentFox builder environments";

  # One nixpkgs pin for every environment: engine/build/build.nix receives
  # this pkgs, so the Rust control plane and the Firefox engine build share
  # one toolchain snapshot.
  inputs.nixpkgs = {
    url = "https://releases.nixos.org/nixpkgs/nixpkgs-26.11pre1057999.afe3d8ac4395/nixexprs.tar.xz";
    flake = false;
  };
  # The engine's Rust: the official toolchain, with the aarch64 target's standard library.
  inputs.rust-overlay = {
    url = "github:oxalica/rust-overlay/404b7a5537f0adc6e5c558a1b94612e683dec504";
    flake = false;
  };

  outputs =
    { nixpkgs, rust-overlay, ... }:
    let
      system = "x86_64-linux";
      pkgs = import nixpkgs {
        inherit system;
        config.allowUnfree = true;
      };
      # The glibc 2.31 toolchain, sysroots and bundled libraries (compat/default.nix).
      compat = import ./compat { inherit pkgs; };
      rustBin = (pkgs.extend (import rust-overlay)).rust-bin;
      engine =
        arch:
        import ./engine/build/shell.nix {
          inherit
            pkgs
            compat
            rustBin
            arch
            ;
        };
    in
    {
      devShells.${system} = {
        # Rust control plane: cargo fmt/test/clippy and Node smoke-test syntax checks.
        linux = pkgs.mkShell {
          packages = with pkgs; [
            git
            jq
            nodejs
            python3
            cargo
            rustc
            clippy
            rustfmt
            iproute2
            curl
            openssl
            openvpn
            procps
            slirp4netns
            tzdata
            util-linux
            wireguard-tools
          ];
          TZDIR = "${pkgs.tzdata}/share/zoneinfo";
        };

        # Firefox engine on the compat toolchain (engine/build/shell.nix), plus the
        # tools engine/Makefile, engine/scripts/build.sh and builder-engine.sh call.
        engine = engine "x86_64";
        engine-aarch64 = engine "aarch64";
      };

      packages.${system} = import ./compat/packages.nix {
        inherit (pkgs) lib;
        inherit compat;
      };
    };
}
