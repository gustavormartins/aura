# Native Linux port — history

See [the native Linux guide](linux-native.md) for current build and test commands. Earlier entries below describe historical milestones.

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

At this initial milestone, the full workspace and executable had not yet been validated on Linux.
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


## Native renderer requirement: compile before interactive rendering

Accepted product constraint (2026-12-15): shader translation, compilation and
pipeline creation must occur in a non-interactive loading phase, not during
active gameplay. Apply this to the proposed native backend and synthetic
graphics validation first. This is a design requirement, not a claim about
the current upstream runtime.

- Distinguish compiled shader modules from complete graphics/compute
  pipelines, including driver compilation. A shader cache hit alone does
  not prove a pipeline is ready.
- Loading must expose progress and errors; readiness requires completion of
  every pipeline in the declared loading manifest, not merely queue submission.
- The interactive path may only select already-ready pipelines. A missing
  required pipeline must transition to a non-interactive loading state or
  report an explicit unsupported configuration, not compile on the frame path
  or silently substitute an incorrect image.
- Bound worker concurrency and memory during loading; keep persistent cache
  separate from user data. Preserve existing Windows cache identity rules.
  Native Vulkan caches must be scoped to compatible device/driver/cache UUID
  and to shader and pipeline configuration. Never reuse incompatible blobs.
- Do not claim that a finite startup manifest covers all dynamically discovered
  pipeline variants; measure misses and treat them as a validation failure for
  the affected interactive session.

Acceptance tests (synthetic assets only): cold cache, warm cache, stale cache,
compile failure, missing pipeline and memory-pressure cases. Instrument
compiler invocations and pipeline creation; assert zero during the interactive
phase. Measure loading time and frame-time distribution separately.

Existing AURA evidence: `distro/AURA/bin/launch-aura.ps1` sets
`LARP_PIPELINE_WAIT_MS=12`; `larp-gpu/src/pipeline/manifest.rs` recognizes
preload and runtime wait settings. This does not guarantee the new constraint.
No runtime behavior or cache keys changed in this documentation commit.

### Readiness gate prototype

`larp-core/src/loading_gate.rs` implements a synchronous, platform-neutral
manifest gate for synthetic renderer validation. Preparation callbacks are
allowed only in Loading; complete manifests may enter Interactive; unknown
interactive keys return to Loading; a preparation error fails the session.
Seven unit tests cover readiness, duplicate and unknown keys, callback
exclusion, misses, failures and fresh-session cache verification requirements.
This is not wired to the existing GPU engine, does not validate cache blobs,
and does not yet enforce actual driver behavior or parallel worker lifecycle.
Native backend integration must provide those guarantees. Cache impact: NONE.

### Native shader library build gate

The Windows DLL validator and D3D12 host test runner are gated to Windows.
CPU-only shader tests remain enabled; the native Linux matrix includes
`larp-shader`. No fake validation result is supplied on Linux. Native
Vulkan shader validation and rendering are not implemented by this change.
The translation algorithm is unchanged, but `emit/mod.rs` participates in
the existing shader source fingerprint: conservatively classify cache
impact as FULL and do not reuse incompatible old translations. Existing
Windows host and validator implementations are retained. Linux CI and
Windows regression validation are pending at publication.

### Prepared pipeline registry prototype

Linux shader CI at commit 9d6f847738d3f875a67ed7e9c0d0ba3c2acb486f
(run 49591171112) completed successfully: 58 shader tests passed, four
ignored, six matrix jobs passed. Windows and Vulkan hardware remain untested.

The new `larp-core::prepared_pipelines` wraps LoadingGate with an owned
registry of backend-returned handles. Rendering only looks up handles;
preparation is restricted to loading. Five tests exercise synthetic handles,
including 1,000 lookups without invoking the compiler, missing pipelines,
backend errors and fresh sessions. The native renderer must still supply
real driver objects, synchronize GPU work and validate persistent cache
identity. No existing GPU path is modified by this prototype. Cache impact:
NONE. New tests pending CI at publication.

### Native Vulkan smoke test

Standalone Linux test with original GLSL compute source compiled to SPIR-V at
test build time, a small C Vulkan FFI helper, and the actual Rust prepared
pipeline registry. CI uses Mesa lavapipe. The test creates two real Vulkan
compute pipelines only in loading, checks 1,000 interactive lookups, submits
three no-op compute dispatches and verifies a miss returns to loading.
No runtime/game assets or binaries are committed. No new Cargo dependencies,
cache keys or production engine modifications. This is compute smoke coverage,
not a graphics renderer or hardware performance test. CI pending at publication.

### GTX 1660 SUPER hardware validation

Mesa smoke passed in run 49592347841: llvmpipe, two creations, 1000
lookups, three dispatches, seven CI jobs successful. No physical GPU was
used. For an independent disposable NVIDIA Linux machine, install the
Vulkan loader/development headers, NVIDIA driver and graphics libraries,
glslangValidator, C compiler/binutils and Rust 1.98.1. From a reviewed
checkout run `bash tests/native-vulkan/run-1660-super.sh`. The test requires
a Vulkan-visible NVIDIA discrete GTX 1660 SUPER; no software fallback can
satisfy that selection. It prints device/driver identity and local heaps.
The script unsets ICD overrides and performs no downloads or installations.
Do not register a persistent personal runner to the public repository.
Hardware execution is pending; no rental has been made. The smoke workload
is not an FPS or performance benchmark. Cache impact: NONE.

### Offscreen graphics validation

Add a synthetic 16x16 RGBA8 framebuffer, original GLSL vertex/fragment
shaders and a real Vulkan graphics pipeline. Preparation allocates resources
and creates the pipeline through PreparedPipelines before interactive mode.
Sixteen draws reuse the handle, copy the image to coherent host memory and
verify all 4,096 pixels against the exact expected RGBA color. Mesa software
CI is the selected test environment; no GTX emulation or 6 GiB budget is
implemented by this test. No swapchain, presentation, production renderer or
performance claim. Cache impact: NONE. CI pending at publication.

### Simulated 6 GiB budget and shader input boundary

The Mesa smoke helper now charges explicit VkDeviceMemory allocations
(including offscreen readback) using VkMemoryRequirements::size. Texture
ownership creates and releases RGBA8 sampled images, memory and views.
The test simulates exhaustion via a bookkeeping reservation, not 6 GiB
of allocated RAM, then verifies actual small allocations, release,
rejection at the limit, recovery and oversized requests. This is a
single-threaded test allocator, not a production residency manager; driver
internal allocation, texture upload/sampling and hardware limits are not
covered. The separate core SPIR-V input decoder checks header structure,
and CI uses spirv-val for the original synthetic graphics shaders. This
does not translate console shaders. Cache impact: NONE. CI pending.

### Sampled mip-chain smoke coverage

Upload original precomputed 4x4, 2x2 and 1x1 RGBA8 mip levels through a
budgeted staging buffer, transition layouts and bind a combined image
sampler. A fragment shader selects each level by screen region; 16 frames
verify 4096 pixels exactly. All pipeline, texture and descriptor setup is
during loading. This tests explicit mip upload and selection, not runtime
mipmap generation, streaming or game-derived assets. Cache impact: NONE.
CI pending at publication.

### Persistent Vulkan pipeline cache smoke

The test backend now supplies VkPipelineCache to compute and graphics
creation. A private temporary file stores the Vulkan payload with an outer
schema/vendor/device/driver/API/cache UUID identity. The loader bounds
payload size and checks the Vulkan version-one header before import.
A two-device-session test exports/imports the cache, recreates usable
pipelines while loading, rejects changed identity/header bytes and
truncation. A cache import is not proof of a cache hit or faster compile;
the driver can discard entries. This is not production cache storage
(no untrusted input, atomic writes or concurrent writers). Existing
Windows cache paths untouched. Cache impact: NONE. CI pending.

### Experimental GFX10 to SPIR-V boundary

A separate larp-shader module emits a minimal compute module for exactly
the canonical synthetic s_endpgm word; existing GFX10 decoder and SSA IR
are checked before emission. All other byte sequences fail explicitly.
Local size 1x1x1 is synthetic, no resource or game stage ABI supported.
CI emits the module through the Rust example, validates it with spirv-val
and dispatches it using the existing loading gate and Vulkan smoke backend.
This is a tiny executable translation subset, not general shader support.
The module and lib.rs are registered in sources(); conservative cache
impact FULL. Existing DXIL translation algorithms are unchanged. CI pending.

### Generated mip chain

The synthetic Vulkan backend checks format blit/filter capability, uploads
only a 4x4 base level, generates 2x2 and 1x1 levels with vkCmdBlitImage
and explicit per-level barriers, then samples three LODs during 16 frames.
The expected red values are 255, approximately 128 and 32 (one UNORM
rounding unit tolerated on filtered levels). Existing precomputed mip
tests remain. This is RGBA8 linear blit coverage, not a general mip
streaming implementation. Cache impact NONE. CI pending.

### Observable scalar translation subset

The experimental emitter now lowers straight-line ordinary SGPR move,
unsigned add/subtract, low-word multiply and bitwise and/or/xor to
SPIR-V. A synthetic compute ABI writes final s0 to storage buffer binding
0, checked by Vulkan readback (expected 32). No vector lanes, SCC consumers,
branches, special registers, real descriptor ABI or external memory
instructions are accepted. The result test is separate from the loading
gate tests; pipeline creation precedes dispatch. This is not a production
GFX10 backend. Cache impact FULL. CI pending.

### Native preparation integration boundary

larp-pipeline now provides a versioned synthetic scalar SPIR-V converter
and a reusable loading-gated preparation API using the existing
content-addressed Cache and PreparedPipelines. The caller must supply
a full pipeline identity and a backend validating SPIR-V and creating
usable handles. Tests cover cold/warm sessions, interactive rejection
and corrupt header failure. No production D3D12 or native renderer call
site is switched; console ABI, loader and HLE integration remain pending.
CI restricts apt to Ubuntu sources after the Microsoft mirror returned
403 in run 49607279834; signature checks remain enabled.
Cache impact NONE for existing DXIL, new separate scalar converter v1.
CI pending.

### Synthetic wave32 vector and condition subset

An independent compute emitter maps 32 local invocations to synthetic
lanes, with zero-initialized VGPRs and explicit immediate EXEC masks.
It lowers simple VOP1/VOP2 integer operations, unsigned scalar comparisons
and SCC conditional select. Masked VGPR writes preserve inactive lanes.
The synthetic output buffer verifies 32 values via Vulkan; no assumption
about real host subgroup size, no branch, memory-opcode, cross-lane, or
console ABI support. The existing scalar converter is unchanged.
Cache impact FULL for shader sources. CI pending.

### Native Wayland WSI probe and hardware suite

An independent SDL2 Wayland-only probe creates a Vulkan surface, selects
a graphics/present queue, creates a FIFO swapchain, acquires an image,
clears and presents one frame. CI runs it against headless Weston with
Lavapipe. Not a production renderer, resize/recovery or timing test.
The strict GTX 1660 SUPER script now runs all synthetic native Vulkan
tests and optionally WSI under an existing Wayland session; it requires
the physical GPU, Vulkan development tools, spirv-val, SDL2 development
headers for WSI and Cargo dependencies. No hardware run was performed.
Cache impact NONE. CI pending.

### Synthetic dword memory translation

Restricted scalar s_load_dword / s_store_dword with a synthetic storage
buffer ABI at s[2:3], input offset 0 and output offset 4, null soffset,
no cache modifiers or raw addresses. Unsupported addresses and operands
are rejected. CI validates the emitted SPIR-V and checks 37 -> 42 with
the input unchanged. No guest virtual address mapping, memory ordering,
general memory opcodes or real console ABI. Cache impact FULL. CI pending.

### Restricted structured SCC branches

The synthetic wave32 emitter now supports a non-nested, forward
conditional skip (s_cbranch_scc0/1) with structured SPIR-V selection
and SSA phi merges. Both taken and fallthrough edges are checked by
the vector fixture: low 16 lanes finish at 10, high 16 stay at 7.
Branch regions cannot change EXEC or SCC, introduce uninitialized
scalar values, nest or loop. Not general control-flow translation.
Cache impact FULL. CI pending.

### Conditional fixture correction

CI run 49609318263 rejected the vector fixture: its branch words used
the SOPC prefix instead of SOPP. Correct s_cbranch_scc1 encoding to
0xbf85_0001. Added explicit decoder, structured SPIR-V opcode/phi counts
and negative loop, nested branch and EXEC mutation tests. General loops
and divergent control flow remain unsupported. Cache impact FULL.
CI pending.
