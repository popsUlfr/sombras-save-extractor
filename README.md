# SOMBRAS: negative frames photo save extractor

![](assets/sombras_save_extractor.webp)

A companion app for the game [SOMBRAS: negative frames](https://store.steampowered.com/app/4553370/SOMBRAS_negative_frames/) allowing you to browse and extract the photos taken in-game.

## Download

## Build

### Linux
```sh
cargo build --release --target x86_64-unknown-linux-gnu
```

### Windows

On a Windows host:
```sh
cargo build --release --target x86_64-pc-windows-msvc
```

On a Linux host use the build wrapper `./build-windows.sh` which pre-compiles the shaders using wine:
```sh
./build-windows.sh
```
