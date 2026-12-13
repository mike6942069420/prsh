{
  description = "dev shell for the project";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  };

  outputs = { self, nixpkgs }: 
    let
      system = "x86_64-linux";
      pkgs = import nixpkgs { inherit system; };
    in {
      devShells.${system}.default = pkgs.mkShell {
        name = "dev-shell";

        buildInputs = with pkgs; [
          # random ci/cd tools
          bashInteractive
          coreutils
          gnumake
          git
          docker

          # rust toolchain
          rustup

          # test
          #apacheHttpd
          python315


        ];

        # Setup environment to use musl target by default
        shellHook = ''
          rustup install stable
          rustup default stable
          #rustup target add x86_64-unknown-linux-musl
        '';
      };

      devShell.${system} = self.devShells.${system}.default;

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
          description = "A shell where the language is Python";
          license = pkgs.lib.licenses.gpl3Only;
          mainProgram = "prsh";
        };
      };
    };
}
