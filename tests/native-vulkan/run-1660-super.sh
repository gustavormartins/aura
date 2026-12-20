#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Run from a reviewed source checkout on a disposable Linux GPU host.
set -euo pipefail
export LC_ALL=C
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.."
unset VK_DRIVER_FILES VK_ICD_FILENAMES VK_ADD_DRIVER_FILES
case "${1:-gtx}" in
    gtx)
        export SMOKE_REQUIRE_1660_SUPER=1
        nvidia-smi --query-gpu=name,memory.total,driver_version --format=csv
        ;;
    lavapipe)
        unset SMOKE_REQUIRE_1660_SUPER
        for icd in /usr/share/vulkan/icd.d/lvp_icd{.x86_64,}.json; do
            if [[ -r "$icd" ]]; then export VK_DRIVER_FILES="$icd"; break; fi
        done
        : "${VK_DRIVER_FILES:?Lavapipe x86-64 ICD missing}"
        ;;
    *) echo "usage: $0 [gtx|lavapipe]" >&2; exit 2 ;;
esac
out="$(mktemp -d)"
trap 'rm -rf "$out"' EXIT
git rev-parse HEAD
cargo +1.98.1 build --locked -p larp
app="${CARGO_TARGET_DIR:-target}/debug/larp"
readelf -h "$app" | grep 'Type:.*DYN'
"$app" probe "$out/cache"
"$app" probe "$out/cache" | tee "$out/warm.log"
grep -q 'cache_loaded=true' "$out/warm.log"
glslangValidator -V --target-env vulkan1.0 -o "$out/smoke.spv" tests/native-vulkan/smoke.comp
spirv-val --target-env vulkan1.0 "$out/smoke.spv"
cc -std=c11 -Wall -Wextra -Werror -fPIC -c crates/larp-gpu/src/vulkan.c -o "$out/vulkan.o"
readelf -rW "$out/vulkan.o" > "$out/relocations"
if grep -Eq 'R_X86_64_32S?([[:space:]]|$)' "$out/relocations"; then
    echo "Absolute 32-bit relocation in Vulkan object" >&2
    exit 1
fi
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
if [[ -n "${WAYLAND_DISPLAY:-}" && "${1:-gtx}" == gtx ]]; then
    cc -std=c11 -Wall -Wextra -Werror -fPIE -pie tests/native-vulkan/wayland.c $(pkg-config --cflags --libs sdl2 vulkan) -o "$out/wsi"
    SDL_VIDEODRIVER=wayland timeout 30 "$out/wsi"
else
    echo "Wayland WSI skipped in this run."
fi
