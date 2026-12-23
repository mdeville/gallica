{
  description = "gallica — a bulk downloader for Gallica (BnF): SDK, CLI and GUI";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    flake-parts = {
      url = "github:hercules-ci/flake-parts";
      inputs.nixpkgs-lib.follows = "nixpkgs";
    };
    crate2nix = {
      url = "github:nix-community/crate2nix";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    inputs:
    inputs.flake-parts.lib.mkFlake { inherit inputs; } {
      # nixpkgs-unstable dropped x86_64-darwin in 26.11.
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "aarch64-darwin"
      ];

      perSystem =
        { pkgs, system, ... }:
        let
          # The toolchain is pinned by rust-toolchain.toml so cargo/rustup and
          # nix agree on the version.
          toolchain = pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;
          inherit (pkgs) lib;
          libs = import ./nix/libs.nix { inherit pkgs; };
          nativeBuildInputs = [ pkgs.pkg-config ];
          # Work environments sometimes export a shared target dir and linker
          # flags; this project builds on its own.
          shellHook = ''
            unset CARGO_TARGET_DIR CARGO_BUILD_TARGET_DIR RUSTFLAGS
            export NIX_CFLAGS_LINK="''${NIX_CFLAGS_LINK//-fuse-ld=mold/}"
          '';

          # Native builds go through crate2nix.
          native = import ./nix/crate2nix.nix {
            inherit pkgs toolchain;
            inherit (inputs) crate2nix;
            src = ./.;
          };
          # Windows x86_64 (MinGW), cross compiled from Linux with a plain cargo
          # build.
          windows = import ./nix/rust-package.nix {
            pkgs = pkgs.pkgsCross.mingw-msvcrt-x86_64;
            toolchain = toolchain.override { targets = [ "x86_64-pc-windows-gnu" ]; };
            src = ./.;
          };
        in
        {
          # Replaces the default pkgs, which has no rust-overlay.
          _module.args.pkgs = import inputs.nixpkgs {
            inherit system;
            overlays = [ (import inputs.rust-overlay) ];
          };

          packages = {
            inherit (native) gallica-tui gallica-gui;
            default = native.gallica-tui;
          }
          // lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
            gallica-tui-windows = windows.gallica-tui;
            gallica-gui-windows = windows.gallica-gui;
          };

          checks = lib.mapAttrs' (name: lib.nameValuePair "test-${name}") native.tests;

          devShells.default = pkgs.mkShell {
            packages = [
              toolchain
              pkgs.cargo-watch
              pkgs.cargo-nextest
              pkgs.cargo-deny
              pkgs.just
              pkgs.just-lsp
              # scripts/release.sh
              pkgs.cargo-zigbuild
              pkgs.zig
              pkgs.gh
              pkgs.shellcheck
            ]
            # scripts/demo-gif.py
            ++ lib.optionals pkgs.stdenv.hostPlatform.isLinux [
              pkgs.ffmpeg-headless
              pkgs.python3
              pkgs.xvfb
            ]
            ++ nativeBuildInputs
            ++ libs.gui
            ++ libs.darwin;
            RUST_SRC_PATH = "${toolchain}/lib/rustlib/src/rust/library";
            # winit and glow load these at run time.
            LD_LIBRARY_PATH = lib.makeLibraryPath libs.gui;
            inherit shellHook;
          };

          # The oldest toolchain the SDK supports, to check that it still
          # builds with it: `nix develop .#msrv --command cargo check -p gallica`.
          devShells.msrv = pkgs.mkShell {
            packages = [
              pkgs.rust-bin.stable."${(lib.importTOML ./crates/gallica/Cargo.toml).package.rust-version}.0".minimal
            ];
            inherit shellHook;
          };

          formatter = pkgs.nixfmt-tree;
        };
    };
}
