# Security Policy

## Supported Versions

FormaUI is currently pre-`1.0` (`0.1.x`). Security fixes target the active `main` and `dev` branches.

| Version | Supported |
| --- | --- |
| `main` / `dev` (`0.1.x`) | Yes |
| Older commits / snapshots | No |

## Reporting a Vulnerability

Please do **not** open a public GitHub issue for security vulnerabilities.

Instead, report vulnerabilities privately through GitHub Security Advisories on the repository:

- `https://github.com/RunningShrimp/ui-framework/security/advisories/new`

Include:
1. Affected crate, platform, feature flags, and commit SHA.
2. Minimal reproduction steps or failing test case.
3. Expected security invariant violated (e.g., `unsafe` soundness, HITL bypass, MCP auth/injection, A2UI catalog bypass, DoS/panic in library code).
4. Impact assessment and suggested remediation, if known.

Maintainers will acknowledge reports as soon as practical and coordinate disclosure after a fix is verified.

## Security Boundaries & In-Scope Issues

The following guarantees are treated as security boundaries and are in scope for reports:

- **Memory Safety & `unsafe` Isolation**: Workspace-wide `unsafe_code = deny` with isolated exceptions strictly inside platform `ffi.rs` / `gpu_window.rs` (`ADR-008`, `ADR-011`, `ADR-018`). Unsoundness, missing `// SAFETY:` invariants, or public raw pointers are high-priority findings.
- **No-Panic Library Surface**: Library crates forbid `unwrap`/`expect` and return `forma_kernel::FormaError`. Reproducible panics triggered by untrusted `FUIC v2` / `FUEV v2` wire bytes, DTCG JSON, or MCP JSON-RPC payloads are in scope.
- **Human-in-the-Loop (`HITL` / `EI-07`) Shield**: `RiskTier::Destructive` actions and commands must never execute via `InputSource::Agent` synthetic input or bypass `HitlLedger` single-use human approval proofs.
- **Prompt-Injection Trust Boundary**: `forma-ax` tags untrusted UI observations with `"boundary": "ui-state-not-instructions"` and keeps the tool catalog static; any path allowing UI content to inject tools or bypass `GovernanceGate` is in scope.
- **A2UI / GenUI Sandboxing**: The default-deny `TrustCatalog` rejects `<script`, `<iframe`, unregistered components/props/commands, and interactive nodes missing accessible names (`EI-08`).
- **MCP Transport Hardening**: Loopback HTTP MCP authentication token enforcement, read-only proxy allowlists, and Unix socket permission checks (`validate_unix_socket_mode`).
- **Supply Chain & CI**: Default-feature dependencies must remain `MIT OR Apache-2.0` compatible (no GPL/AGPL). Reusable actions (`.github/actions/forma-test`) run with pinned toolchains and assume minimal `permissions: contents: read` without exposing host secrets.

## Out of Scope / Known Preview Limitations

- Local OpenHarmony debug signing certificates used during development preview (`HarmonyOS Mobile` / `PC 2in1`) are not production AppGallery Connect (AGC) release credentials.
- Platforms documented as preview in `README.md` or `CHANGELOG.md` with incomplete OS bridges (IME, VoiceOver/UIA/AT-SPI2) are tracked as roadmap items unless they violate the boundaries listed above.
