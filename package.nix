# prsh, in the form nixpkgs uses: `callPackage ./package.nix { }`. The result sees no extra Python
# packages, and `.withPackages (ps: [ ps.requests ])` gives one that does.
{
  lib,
  rustPlatform,
  python3, # nixpkgs' default: its packages are prebuilt in the binary cache
  makeBinaryWrapper,
  runCommand,
  pandoc,
  installShellFiles,
  strace,
  bashInteractive,
  util-linux, # `setsid`
}:
let
  version = (lib.importTOML ./Cargo.toml).package.version;
  unwrapped = rustPlatform.buildRustPackage {
    pname = "prsh";
    inherit version;
    src = ./.;
    cargoLock.lockFile = ./Cargo.lock;
    # pyo3 asks this Python how to link to it. The binary then uses its libpython.
    nativeBuildInputs = [
      python3
      pandoc
      installShellFiles
    ];
    buildInputs = [ python3 ];
    nativeCheckInputs = [
      strace
      bashInteractive
      util-linux
    ];
    # `man prsh`: the README, which is the spec, without what is only for GitHub (man.lua).
    postInstall = ''
      pandoc README.md --from gfm --lua-filter man.lua --standalone --to man \
        -M title=PRSH -M section=1 -M header="User Commands" -M footer="prsh ${version}" -o prsh.1
      installManPage prsh.1
    '';
    meta = {
      description = "Shell with Python as its language";
      homepage = "https://github.com/mike6942069420/prsh";
      changelog = "https://github.com/mike6942069420/prsh/blob/v${version}/CHANGELOG.md";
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
        makeBinaryWrapper ${unwrapped}/bin/prsh $out/bin/prsh --inherit-argv0 \
          --set NIX_PYTHONPATH ${env}/${python3.sitePackages} \
          --set NIX_PYTHONEXECUTABLE ${env}/bin/python3
        ln -s ${unwrapped}/share $out/share
      '';
in
withPackages (ps: [ ])
