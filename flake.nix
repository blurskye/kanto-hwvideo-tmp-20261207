{
  description = "Pinned Kanto builder environments";
  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.05";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    # AgentFox's pin (agentfox/flake.nix): the compat toolchain and the bundled
    # libraries are the same derivations in both flakes.
    agentfox-nixpkgs = {
      url = "https://releases.nixos.org/nixpkgs/nixpkgs-26.11pre1057999.afe3d8ac4395/nixexprs.tar.xz";
      flake = false;
    };
  };
  outputs =
    {
      nixpkgs,
      rust-overlay,
      agentfox-nixpkgs,
      ...
    }:
    let
      system = "x86_64-linux";
      pkgs = import nixpkgs {
        inherit system;
        overlays = [ rust-overlay.overlays.default ];
        config = {
          allowUnfree = true;
          android_sdk.accept_license = true;
        };
      };
      compat = import ./agentfox/compat {
        pkgs = import agentfox-nixpkgs {
          inherit system;
          config.allowUnfree = true;
        };
      };
    in
    {
      devShells.${system} = import ./build.nix { inherit pkgs compat; };
      packages.${system} = import ./agentfox/compat/packages.nix {
        inherit (pkgs) lib;
        inherit compat;
      };
    };
}
