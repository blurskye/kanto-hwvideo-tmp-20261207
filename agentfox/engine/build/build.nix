{ pkgs }:
let
  buildMozilla = opts:
    pkgs.callPackage
      (import "${pkgs.path}/pkgs/build-support/build-mozilla-mach/default.nix" (opts // {
        pname = "agentfox-engine";
        version = "152.0.4";
        packageVersion = "152.0.4";
        # Only the toolchain, flags and hooks are used from this derivation.
        # The builder keeps Firefox source and objdir outside the Nix store.
        src = null;
        binaryName = "agentfox";
        applicationName = "AgentFox";
        branding = "browser/branding/unofficial";
        requireSigning = false;
        allowAddonSideload = true;
        extraConfigureFlags = (opts.extraConfigureFlags or [ ]) ++ [
          "--disable-backgroundtasks"
          "--disable-default-browser-agent"
          "--disable-system-policies"
          "--disable-bootstrap"
          "--with-unsigned-addon-scopes=app,system"
        ];
      }))
      {
        ltoSupport = false;
        pgoSupport = false;
        enableOfficialBranding = false;
        enableDebugSymbols = false;
        crashreporterSupport = false;
      };
  firefox = import "${pkgs.path}/pkgs/applications/networking/browsers/firefox/packages/firefox.nix" {
    inherit (pkgs) stdenv lib callPackage fetchurl nixosTests;
    buildMozillaMach = buildMozilla;
  };
in
firefox.overrideAttrs (old: {
  # Build with the libraries in the verified Firefox source tarball (NSS,
  # NSPR, codecs, etc.), not independently upgraded system copies.
  configureFlags = builtins.filter (
    flag:
    !(
      pkgs.lib.hasPrefix "--with-system-" flag
      || pkgs.lib.hasPrefix "--with-distribution-id=" flag
      || flag == "--enable-system-pixman"
    )
  ) old.configureFlags;
})
