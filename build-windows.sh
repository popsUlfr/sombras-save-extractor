#!/usr/bin/env bash
# Cross-build the Windows release. Caches the Windows SDK's fxc.exe and the
# compiled gpui D3D11 shaders in .winbuild/ (gitignored); recompiles shaders
# only when gpui's shader sources change. Requires: cargo-xwin, wine, curl, unzip.
set -euo pipefail
cd "$(dirname "$0")"

CACHE=.winbuild
SDK_VER=10.0.28000.2705
mkdir -p "$CACHE"

cargo fetch -q # unpacks the registry sources on a fresh clone
hlsl=$(ls -d "$HOME"/.cargo/registry/src/*/gpui_renderer_d3d11-*/src/shaders.hlsl | sort -V | tail -1)
hash=$(sha256sum "$hlsl" | cut -d' ' -f1)

# Compiled shaders are cached under the hash of their sources.
if [ "$(cat "$CACHE/shaders.sha256" 2>/dev/null)" != "$hash" ]; then
	if [ ! -f "$CACHE/fxc/fxc.exe" ]; then
		[ -f "$CACHE/sdk.nupkg" ] || curl -sSL --retry 3 -o "$CACHE/sdk.nupkg" \
			"https://api.nuget.org/v3-flatcontainer/microsoft.windows.sdk.cpp/${SDK_VER}/microsoft.windows.sdk.cpp.${SDK_VER}.nupkg"
		mkdir -p "$CACHE/fxc"
		unzip -q -j "$CACHE/sdk.nupkg" 'c/bin/*/x64/fxc.exe' 'c/bin/*/x64/d3dcompiler_47.dll' -d "$CACHE/fxc"
		rm -f "$CACHE/sdk.nupkg"
	fi
	mkdir -p "$CACHE/shaders"
	for module in quad opaque_quad shadow path_tile underline monochrome_sprite subpixel_sprite polychrome_sprite; do
		for pair in vertex:vs fragment:ps; do
			# fxc.exe runs under wine and needs Windows paths.
			wine "$CACHE/fxc/fxc.exe" /nologo /T "${pair#*:}_4_1" /E "${module}_${pair%%:*}" \
				/Fo "$(winepath -w "$CACHE/shaders/${module}_${pair#*:}.cso")" /O3 \
				"$(winepath -w "$hlsl")" >/dev/null
		done
	done
	echo "$hash" >"$CACHE/shaders.sha256"
fi

GPUI_SHADERS_DIR="$PWD/$CACHE/shaders" cargo xwin build --release --target x86_64-pc-windows-msvc "$@"
