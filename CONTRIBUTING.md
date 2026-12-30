# Contributing to FormaUI

Thank you for contributing to FormaUI. Every contribution is governed by the repository invariants in [`AGENTS.md`](AGENTS.md), [`ADR-017`](docs/adr/ADR-017-CODE-IS-A-LIABILITY.md), [`ADR-018`](docs/adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md), and [`ADR-024`](docs/adr/ADR-024-ERGONOMIC-V2-RADICAL-REDESIGN.md).

## 1. Mandatory 4-Step Workflow

1. **Reproduce First**: Write or run a failing test (`cargo test -p <crate>`) or CLI smoke check to confirm a red baseline before editing.
2. **Locate Structurally**: Inspect specific files and symbols rather than dumping full directory trees.
3. **Minimal Atomic Edit**: Make the smallest change scoped to one crate or behavior. Name tests by behavior and place them in `#[cfg(test)] mod tests` (or crate integration tests).
4. **Verify & Converge**: Run the full gate suite below before opening a pull request. If the same error occurs twice or retries exceed three, stop and re-read the relevant specification in `docs/sdd/` or `docs/adr/`.

## 2. Hard Architecture Boundaries

- **Code is a Liability (`ADR-017`)**: Reuse or delete existing code before adding new code; keep tests, diagnostics, and safety checks intact.
- **Core Crate Lock (`ADR-018`)**: `crates/` is strictly locked at **11** core crates arranged in a downward-only `L0–L4` DAG:
  - **L0**: `forma-kernel` (`no_std + alloc`, zero external dependencies, no sibling deps).
  - **L1**: `forma-layout`, `forma-text`, `forma-render` (depend only on `forma-kernel`, never on each other).
  - **L2**: `forma-design` (depends only on `forma-kernel`, `no_std + alloc`).
  - **L3**: `forma-runtime`, `forma-platform`, `forma-rust-dsl`, `forma-runtime-ts` (acyclic).
  - **L4**: `forma-ax`, `forma-cli`.
  - Supporting crates belong outside `crates/` in `apps/`, `bindings/`, `packages/`, `examples/`, or `tests/`.
- **No Unapproved `unsafe` or Panics**: Workspace sets `unsafe_code = "deny"` (isolated strictly to platform `ffi.rs` / `gpu_window.rs` with `// SAFETY:` comments), `unwrap_used = "deny"`, and `expect_used = "deny"` in non-test library/app code. Return `forma_kernel::FormaError`.
- **Flat Rust API**: Scene/render node handles are `Copy` generational `NodeId`; reactive handles are `Clone` non-`Copy` (`ADR-013`). Public APIs do not return borrowed `<'a>` lifetimes.
- **Frozen Constants & `v1.0` Contract**: Do not alter `MAX_REACTIVE_DEPTH` (`64`), `MAX_LAYOUT_PASSES` (`4`), `LAYOUT_HYSTERESIS_DP` (`4.0`), `DirtyFlags`, or any frozen `ADR-025` surface without updating `docs/architecture/` and writing an ADR first.

## 3. Dependencies & Licensing

- FormaUI is dual-licensed under `MIT OR Apache-2.0` (`LICENSE-MIT`, `LICENSE-APACHE`).
- Default-feature transitive dependencies must be compatible with `MIT OR Apache-2.0` (no GPL/AGPL in the default feature tree).
- Before adding any external dependency, register it in [`docs/design/DEPENDENCY-REGISTRY.md`](docs/design/DEPENDENCY-REGISTRY.md). `forma-cli arch-lint` verifies dependencies against `cargo metadata`. `forma-kernel` remains zero-dependency.

## 4. Branch Flow & Pull Request Gates

- Branch flow defined in `.github/workflows/branch-flow.yml` (verified locally via `bash scripts/local-ci.sh --job act` while cloud GitHub Actions is disabled): open pull requests from `feat/*` (or `fix/*`, `docs/*`, `chore/*`) into `dev`, then promote `dev` -> `main`.
- Keep `AGENTS.md` strictly `<= 3000` chars.
- Run these checks before opening a PR (macOS + Linux container when modifying runtime/platform code):

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace
cargo build -p forma-kernel --no-default-features
cargo run -q -p forma-cli -- arch-lint
cargo run -q -p forma-cli -- codegen-ir --check
test $(wc -m < AGENTS.md) -le 3000
```

For Linux cross-verification with Podman:

```sh
podman run --rm -v "$PWD:/work" -w /work docker.io/library/rust:1.99-trixie cargo test --workspace
```

For the combined local gate, run `bash scripts/gate.sh` (supports `--with-wasm` and `--with-linux`).

For the primary local CI gate (8 default stages: `lint`, Podman-backed `act`, `gates-macos`, `gates-linux`, `android-ndk`, `cross-check`, `standalone`, `embedded`) and release-readiness checks:

```sh
# Primary local CI gate (skip act/gates-linux with --skip-podman)
bash scripts/local-ci.sh

# Verify .github/workflows/branch-flow.yml locally via act + Podman (brew install act)
bash scripts/local-ci.sh --job act

# Opt-in v0.1.0 release-readiness gate (excluded from --job all)
bash scripts/check-release.sh
```

## 5. Documentation & Licensing of Contributions

- Document public Rust items with `///` citing the governing spec/ADR; use `//` comments only to explain *why*.
- By submitting a contribution, you agree that it is licensed under the same dual `MIT OR Apache-2.0` license as the project.
