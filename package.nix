# prsh, in the form nixpkgs uses: `callPackage ./package.nix { }`. The result sees no extra Python
# packages; `.withPackages (ps: [ ps.requests ])` gives one that does.
{
  lib,
  rustPlatform,
  python3, # nixpkgs' default: its packages are prebuilt in the binary cache
  makeBinaryWrapper,
  runCommand,
}:
let
  unwrapped = rustPlatform.buildRustPackage {
    pname = "prsh";
    version = (lib.importTOML ./Cargo.toml).package.version;
    src = ./.;
    cargoLock.lockFile = ./Cargo.lock;
    # pyo3 asks this Python how to link to it; the binary then uses its libpython.
    nativeBuildInputs = [ python3 ];
    buildInputs = [ python3 ];
    meta = {
      description = "Shell whose language is Python";
      license = lib.licenses.gpl3Only;
      mainProgram = "prsh";
    };
  };

  # Nix's Python reads both variables at startup and removes them, so commands don't inherit them.
  withPackages =
    f:
    let
      env = python3.withPackages f;
    in
    runCommand "prsh-${unwrapped.version}"
      {
        nativeBuildInputs = [ makeBinaryWrapper ];
        inherit (unwrapped) meta;
        passthru = { inherit withPackages; };
      }
      ''
        makeBinaryWrapper ${unwrapped}/bin/prsh $out/bin/prsh \
          --set NIX_PYTHONPATH ${env}/${python3.sitePackages} \
          --set NIX_PYTHONEXECUTABLE ${env}/bin/python3
      '';
in
withPackages (ps: [ ])
