# SOMBRAS: negative frames photo save extractor

![](assets/sombras_save_extractor.webp)

A companion app for the game [SOMBRAS: negative frames](https://store.steampowered.com/app/4553370/SOMBRAS_negative_frames/) allowing you to browse and extract the photos taken in-game.

## Download

The latest version is on the [releases page](https://github.com/popsUlfr/sombras-save-extractor/releases), or use the direct links:

- **Windows** (10/11, 64-bit): [sombras-save-extractor.exe](https://github.com/popsUlfr/sombras-save-extractor/releases/latest/download/sombras-save-extractor.exe)
- **Linux** (x86_64): [sombras-save-extractor](https://github.com/popsUlfr/sombras-save-extractor/releases/latest/download/sombras-save-extractor)
  + download the file, mark it executable (right-click → Properties → *Allow executing*, or `chmod +x`), and run it.

Your photos are loaded automatically from the game's save folder (`%LOCALAPPDATA%\Sombras\Saved\SaveGames` on Windows, `~/.local/share/Steam/steamapps/compatdata/4553370/pfx/drive_c/users/steamuser/AppData/Local/Sombras/Saved/SaveGames` under Steam/Proton on Linux), or open any `.sav` file manually.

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
