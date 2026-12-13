{
  description = "prsh, a shell whose language is Python";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  };

  outputs =
    { self, nixpkgs }:
    let
      system = "x86_64-linux";
      pkgs = import nixpkgs { inherit system; };
    in
    {
      # `nix develop`: cargo and the Python that pyo3 links against.
      devShells.${system}.default = pkgs.mkShell {
        buildInputs = [
          pkgs.rustup
          pkgs.python315
        ];
        shellHook = ''
          rustup default stable  # installs it the first time
        '';
      };

      # `nix build`, or `inputs.prsh.packages.x86_64-linux.default` in a NixOS config.
      packages.${system}.default = pkgs.rustPlatform.buildRustPackage {
        pname = "prsh";
        version = "0.1.0";
        src = ./.;
        cargoLock.lockFile = ./Cargo.lock;
        # pyo3 asks this Python how to link to it; the binary then uses its libpython.
        nativeBuildInputs = [ pkgs.python315 ];
        buildInputs = [ pkgs.python315 ];
        meta = {
          description = "Shell whose language is Python";
          license = pkgs.lib.licenses.gpl3Only;
          mainProgram = "prsh";
        };
      };
    };
}
