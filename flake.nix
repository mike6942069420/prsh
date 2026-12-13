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
      python = pkgs.python3; # nixpkgs' default: its packages are prebuilt in the binary cache

      prsh = pkgs.rustPlatform.buildRustPackage {
        pname = "prsh";
        version = (builtins.fromTOML (builtins.readFile ./Cargo.toml)).package.version;
        src = ./.;
        cargoLock.lockFile = ./Cargo.lock;
        # pyo3 asks this Python how to link to it; the binary then uses its libpython.
        nativeBuildInputs = [ python ];
        buildInputs = [ python ];
        meta = {
          description = "Shell whose language is Python";
          license = pkgs.lib.licenses.gpl3Only;
          mainProgram = "prsh";
        };
      };

      # prsh, seeing the Python packages `f` picks: `withPackages (ps: [ ps.requests ])`. Nix's
      # Python reads both variables at startup and removes them, so commands don't inherit them.
      withPackages =
        f:
        let
          env = python.withPackages f;
        in
        pkgs.runCommand "prsh-${prsh.version}"
          {
            nativeBuildInputs = [ pkgs.makeBinaryWrapper ];
            inherit (prsh) meta;
            passthru = { inherit withPackages; };
          }
          ''
            makeBinaryWrapper ${prsh}/bin/prsh $out/bin/prsh \
              --set NIX_PYTHONPATH ${env}/${python.sitePackages} \
              --set NIX_PYTHONEXECUTABLE ${env}/bin/python3
          '';
    in
    {
      # `nix develop`: cargo and the Python that pyo3 links against.
      devShells.${system}.default = pkgs.mkShell {
        buildInputs = [
          pkgs.rustup
          python
        ];
        shellHook = ''
          rustup default stable  # installs it the first time
        '';
      };

      packages.${system} = {
        # `nix build`, or in a NixOS config `inputs.prsh.packages.x86_64-linux.default`, or with
        # Python packages `(inputs.prsh.packages.x86_64-linux.default.withPackages (ps: [ ... ]))`.
        default = withPackages (ps: [ ]);

        # `nix build .#vscode`: the VS Code extension, for `code --install-extension result/*.vsix`.
        vscode =
          let
            version = (builtins.fromJSON (builtins.readFile ./editors/vscode/package.json)).version;
          in
          pkgs.runCommand "prsh-vscode-${version}"
            {
              nativeBuildInputs = [
                pkgs.vsce
                pkgs.nodejs
              ];
            }
            ''
              cp -r ${./editors/vscode} ext && chmod -R u+w ext && cd ext
              cp ${./LICENSE} LICENSE
              mkdir $out
              HOME=$TMPDIR vsce package --allow-missing-repository --no-dependencies -o $out/
            '';
      };
    };
}
