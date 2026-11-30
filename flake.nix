{
  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";

    crane.url = "github:ipetkov/crane";

    flake-utils.url = "github:numtide/flake-utils";

    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    {
      nixpkgs,
      crane,
      flake-utils,
      rust-overlay,
      ...
    }:
    flake-utils.lib.eachDefaultSystem (
      system:
      let
        pkgs = import nixpkgs {
          inherit system;
          overlays = [ (import rust-overlay) ];
        };

        rust-toolchain = pkgs.rust-bin.stable.latest.default.override {
          extensions = [
            "rust-src"
            "rust-analyzer"
          ];
        };

        craneLib = (crane.mkLib pkgs).overrideToolchain rust-toolchain;

        bawa = craneLib.buildPackage {
          src = craneLib.cleanCargoSource ./.;

          # The root manifest is a virtual workspace without a package name.
          pname = "bawa";

          # `default-members` would otherwise limit the check phase to `bawa`.
          cargoTestExtraArgs = "--workspace";

          buildInputs = [ ];
        };
      in
      {
        packages.default = bawa;

        devShells.default = craneLib.devShell {
          inputsFrom = [ bawa ];

          packages = with pkgs; [
            cargo-edit
          ];
        };
      }
    );
}
