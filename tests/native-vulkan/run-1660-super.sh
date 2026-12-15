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
cc -std=c11 -Wall -Wextra -Werror -c tests/native-vulkan/vulkan.c -o "$out/vulkan.o"
ar rcs "$out/libsmoke.a" "$out/vulkan.o"
SMOKE_SPV="$out/smoke.spv" rustc +1.98.1 --edition=2024 --test tests/native-vulkan/smoke.rs -L "native=$out" -l static=smoke -l vulkan -o "$out/smoke"
"$out/smoke" native_vulkan_pipeline_gate --exact --nocapture
