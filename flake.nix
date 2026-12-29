{
  description = "Latch backend development shell";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/a349d4b3ce421fa2a68b233bf13609665ebf0884";

  outputs =
    { nixpkgs, ... }:
    {
      devShells = nixpkgs.lib.genAttrs [ "x86_64-linux" "aarch64-linux" ] (
        system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
          backend = pkgs.mkShell {
            packages = with pkgs; [
              cargo
              clippy
              curl
              docker-client
              docker-compose
              jq
              pkg-config
              postgresql_17
              python3
              rustc
              rustfmt
              sqlx-cli
            ];

            buildInputs = [ pkgs.openssl ];
          };
        in
        {
          inherit backend;
          default = backend;
        }
      );
    };
}
