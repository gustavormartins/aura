# Native Linux port — initial scope

Upstream baseline: `fc74200a8f4940683786c1a29f8671acca60a445`.
Branch: `linux-port` in the Blohsh fork. License: upstream GPL-3.0-or-later.

## First change: platform storage

Native Linux defaults now honor XDG_CACHE_HOME and XDG_DATA_HOME separately.
Persistent data is never intentionally defaulted to the disposable cache.
Relative and empty XDG paths are ignored. Existing explicit LARP_* overrides
and non-Linux defaults are unchanged. Previous data is not moved or deleted.
If migrating existing local data, back it up and set the explicit data path
until you verify its location.

## Compilation gates (no proprietary input required)

1. `larp-formats` and `larp-core`: portable Rust baseline.
2. `larp-pe`: read-only format parsing with synthetic fixtures.
3. `larp-tracy` without optional instrumentation: platform gating.
4. Assess remaining offline libraries individually before any host GPU work.
5. Design a native Vulkan test backend with original synthetic graphics samples.

Run the selected portable crates from an audited checkout:
```sh
cargo test --locked -p larp-core -p larp-formats -p larp-pe -p larp-tracy
```

The complete workspace and executable are not claimed to build on Linux.
The original Win32/D3D12 renderer is unchanged. No shader cache keys,
platform-specific NVIDIA driver settings, or Windows execution paths changed.
No binaries, game files, keys or proprietary inputs are included.

## Validation status

Five portable crates passed on Ubuntu 24.04 at commit 81f55b5db38b9ab158a180626abca9f8ae8a1ab9 (Actions run 49587688517), including the extracted frame scheduling tests in larp-core. The Windows GPU wrapper and hardware remain untested. Cache impact: NONE.


## LarpCity candidate source audit — 2026-12-15

Candidate: https://github.com/larpcity-build/larpcity (main, observed commit
`b0e4a515543fbdf1a04e6a2b8492f31c3e58c7b4d340a6f8f04c27aad95fe6b0`).
The candidate declares GPL-3.0-or-later in Cargo.toml and includes GPLv3
license text. Its provenance relative to the original upstream still needs
verification before importing material. It is not a complete native Linux
backend: the visible tree includes six libraries but lacks larp-gpu,
larp-loader, larp-hle and apps/larp. No Linux/Proton/Vulkan-specific paths
were found by filename inspection. The root Cargo manifest refers to
crates/* and apps/* despite the partial export using top-level crate folders.

The tree exposes 87 matching-path files and six candidate-only files across
the six libraries. Object IDs are not directly comparable (different hash
lengths); compare file contents, not blob IDs. Direct content inspection:

- larp-formats/Cargo.toml and larp-tracy/Cargo.toml match the fork.
- larp-core/src/config.rs retains the cache/data default conflation;
  keep our Linux XDG correction.
- larp-formats/tests/volume_depth_pitch.rs checks overlapping depth slices;
  equivalent validation and a same-named test already exist in AURA's
  larp-formats/src/texture.rs. No duplicate import.
- larp-core/src/policy.rs differs; do not replace existing data isolation.
- Shader source/build changes need a separate provenance and cache-key review;
  do not import blindly or change shader-cache policy.

Next gate: compare candidate-only changes in general-purpose libraries,
retain existing regression tests, and validate only with synthetic or
authorized samples. No external executables or game data are to be fetched
or committed by this workflow. No source was imported in this audit.
