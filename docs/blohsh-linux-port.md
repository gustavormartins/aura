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

Three Linux-specific regression tests were added; compilation and test execution
are pending on a suitable Rust runner. Cache impact: NONE.
