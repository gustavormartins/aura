#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Run from a reviewed source checkout on a disposable Linux GPU host.
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.."
export SMOKE_REQUIRE_1660_SUPER=1
unset VK_DRIVER_FILES VK_ICD_FILENAMES VK_ADD_DRIVER_FILES
out="$(mktemp -d)"
trap 'rm -rf "$out"' EXIT
git rev-parse HEAD
nvidia-smi --query-gpu=name,memory.total,driver_version --format=csv
glslangValidator -V --target-env vulkan1.0 -o "$out/smoke.spv" tests/native-vulkan/smoke.comp
cc -std=c11 -Wall -Wextra -Werror -fPIC -c tests/native-vulkan/vulkan.c -o "$out/vulkan.o"
ar rcs "$out/libsmoke.a" "$out/vulkan.o"
SMOKE_SPV="$out/smoke.spv" rustc +1.98.1 --edition=2024 --test tests/native-vulkan/smoke.rs -L "native=$out" -l static=smoke -l vulkan -o "$out/smoke"
"$out/smoke" native_vulkan_pipeline_gate --exact --nocapture

SMOKE_CACHE_DIR="$out" "$out/smoke" native_pipeline_cache_roundtrip --exact --nocapture
glslangValidator -V --target-env vulkan1.0 -o "$out/vert.spv" tests/native-vulkan/offscreen.vert
glslangValidator -V --target-env vulkan1.0 -o "$out/frag.spv" tests/native-vulkan/offscreen.frag
glslangValidator -V --target-env vulkan1.0 -o "$out/sampled.spv" tests/native-vulkan/sampled.frag
for name in vert frag sampled; do spirv-val --target-env vulkan1.0 "$out/$name.spv"; done
SAMPLED_SPV="$out/sampled.spv" VERT_SPV="$out/vert.spv" FRAG_SPV="$out/frag.spv" rustc +1.98.1 --edition=2024 --test tests/native-vulkan/graphics.rs -L "native=$out" -l static=smoke -l vulkan -o "$out/graphics"
for test in native_offscreen_graphics native_texture_budget native_sampled_mip_chain native_generated_mip_chain; do
    "$out/graphics" "$test" --exact --nocapture
done
cargo +1.98.1 run --locked -p larp-shader --example emit_synthetic_spirv -- "$out/translated.spv"
spirv-val --target-env vulkan1.0 "$out/translated.spv"
TRANSLATED_SPV="$out/translated.spv" "$out/smoke" native_translated_empty_compute --exact --nocapture
for mode in scalar vector memory; do
    cargo +1.98.1 run --locked -p larp-shader --example emit_synthetic_spirv -- "$out/$mode.spv" "$mode"
    spirv-val --target-env vulkan1.0 "$out/$mode.spv"
done
SCALAR_SPV="$out/scalar.spv" "$out/smoke" native_translated_scalar_compute --exact --nocapture
VECTOR_SPV="$out/vector.spv" "$out/smoke" native_translated_vector_compute --exact --nocapture
MEMORY_SPV="$out/memory.spv" "$out/smoke" native_translated_memory_compute --exact --nocapture
if [[ -n "${WAYLAND_DISPLAY:-}" ]]; then
    cc -std=c11 -Wall -Wextra -Werror tests/native-vulkan/wayland.c $(pkg-config --cflags --libs sdl2 vulkan) -o "$out/wsi"
    SDL_VIDEODRIVER=wayland timeout 30 "$out/wsi"
else
    echo "Wayland WSI not tested: no Wayland session."
fi
