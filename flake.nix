{
  description = "LongVoxel — sparse-voxel ray tracing engine (Rust + Vulkan)";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs = { self, nixpkgs }:
    let
      system = "x86_64-linux";
      pkgs = nixpkgs.legacyPackages.${system};
    in {
      devShells.${system}.default = pkgs.mkShell {
        packages = with pkgs; [
          shaderc              # glslc
          python3              # measurement and shader verification tools
          vulkan-loader
          vulkan-validation-layers
          vulkan-tools         # vulkaninfo
          pkg-config
          # windowing (used by the interactive viewer)
          wayland
          libxkbcommon
        ];
        env = {
          LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath [
            pkgs.vulkan-loader
            pkgs.wayland
            # winit dynamically loads its X11 backend on Xorg and Xwayland.
            pkgs.libx11
            pkgs.libxcb
            pkgs.libxcursor
            pkgs.libxi
            pkgs.libxrandr
            pkgs.libpulseaudio
            pkgs.libxkbcommon
          ];
          VK_LAYER_PATH =
            "${pkgs.vulkan-validation-layers}/share/vulkan/explicit_layer.d";
        };
      };
    };
}
