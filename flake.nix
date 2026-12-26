{
  description = "prsh: Python as your shell";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  };

  outputs =
    { self, nixpkgs }:
    let
      system = "x86_64-linux";
      pkgs = import nixpkgs {
        inherit system;
        overlays = [ self.overlays.default ];
      };
    in
    {
      # In a NixOS config: `nixpkgs.overlays = [ inputs.prsh.overlays.default ];`, then `pkgs.prsh`, or
      # with Python packages `(pkgs.prsh.withPackages (ps: [ ps.requests ]))`. prsh is then built with
      # the system's nixpkgs, not this flake's.
      overlays.default = final: prev: { prsh = final.callPackage ./package.nix { }; };

      # `nix develop`: cargo, the Python that pyo3 links against, and the tests' programs.
      devShells.${system}.default = pkgs.mkShell {
        buildInputs = [
          pkgs.rustup
          pkgs.python3
          pkgs.strace
          pkgs.bashInteractive
          pkgs.util-linux # `setsid`
        ];
        shellHook = ''
          rustup default stable  # installs it the first time
        '';
      };

      packages.${system} = {
        # `nix build`: prsh built with this flake's nixpkgs.
        default = pkgs.prsh;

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
              HOME=$TMPDIR vsce package --no-dependencies -o $out/
            '';
      };
    };
}
