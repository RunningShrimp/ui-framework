"""HIL verification suite for Forma-HMI-Twin (HT-FD6, SPEC-V3-05 AC2).

Drives the compiled Rust ``forma-hmi-twin`` binary as the SSOT for fault injection,
interlock lockout, out-of-bounds clamping, HITL approval/replay/rollback, and FHMC
whitelist checks. Also attempts to import ``bindings/forma-uniffi/python/forma_ui``
and gracefully skips the native cdylib smoke test when the UniFFI module is unbuilt.
"""

from __future__ import annotations

import json
import subprocess
import sys
import unittest
from pathlib import Path

APP_DIR = Path(__file__).resolve().parent.parent
REPO_ROOT = APP_DIR.parent.parent
UNIFFI_PY_DIR = REPO_ROOT / "bindings" / "forma-uniffi" / "python"
MANIFEST_PATH = APP_DIR / "Cargo.toml"

sys.dont_write_bytecode = True
if str(UNIFFI_PY_DIR) not in sys.path:
    sys.path.insert(0, str(UNIFFI_PY_DIR))

try:
    import forma_ui  # type: ignore[import-not-found]
except ImportError:
    forma_ui = None


def _run_scenario(name: str) -> dict:
    cmd = [
        "cargo",
        "run",
        "-q",
        "--offline",
        "--manifest-path",
        str(MANIFEST_PATH),
        "--",
        "--hil-scenario",
        name,
    ]
    proc = subprocess.run(cmd, capture_output=True, text=True, check=False)
    if proc.returncode != 0:
        raise AssertionError(
            f"forma-hmi-twin --hil-scenario {name} failed (rc={proc.returncode}): "
            f"stderr={proc.stderr!r} stdout={proc.stdout!r}"
        )
    return json.loads(proc.stdout.strip())


class TestHmiTwinHil(unittest.TestCase):
    """End-to-end HIL regression scenarios backed by the Rust domain SSOT."""

    @classmethod
    def setUpClass(cls) -> None:
        cls.results = _run_scenario("all")

    def test_overtemp_fault_triggers_interlock_and_estop_requires_ack(self) -> None:
        data = self.results["fault_alarm_interlock"]
        self.assertEqual(data["critical_mode"], "INTERLOCK_LOCKED")
        self.assertTrue(data["blocked_by_interlock"])
        self.assertEqual(data["estop_mode"], "EMERGENCY_STOP")
        self.assertEqual(data["reset_without_ack"], 0)
        self.assertEqual(data["reset_with_ack"], 1)

    def test_out_of_bounds_and_nan_proposals_are_rejected(self) -> None:
        data = self.results["out_of_bounds"]
        self.assertTrue(data["kp_rejected"])
        self.assertTrue(data["nan_rejected"])
        self.assertTrue(data["submit_oob_rejected"])

    def test_hitl_blocks_missing_agent_toctou_expiry_and_replay_then_rolls_back(self) -> None:
        data = self.results["hitl_lifecycle"]
        self.assertTrue(data["missing_rejected"])
        self.assertTrue(data["toctou_rejected"])
        self.assertTrue(data["agent_rejected"])
        self.assertTrue(data["applied"])
        self.assertEqual(data["audit_hash_len"], 64)
        self.assertTrue(data["replay_rejected"])
        self.assertAlmostEqual(data["rolled_back_kp"], data["initial_kp"], places=4)

        expiry = self.results["hitl_expiry"]
        self.assertTrue(expiry["expired_rejected"])

    def test_fhmc_route_whitelist_and_offline_autonomous_queue(self) -> None:
        fhmc = self.results["fhmc_whitelist"]
        self.assertTrue(fhmc["roundtrip_ok"])
        self.assertLessEqual(fhmc["wire_bytes"], 128 * 1024)
        self.assertTrue(fhmc["evil_rejected"])

        offline = self.results["offline_autonomous"]
        self.assertTrue(offline["online_at_2s"])
        self.assertTrue(offline["offline_at_5s"])
        self.assertEqual(offline["pending_len"], 2)
        self.assertEqual(offline["dropped_count"], 1)

    def test_uniffi_native_harness_smoke(self) -> None:
        if forma_ui is None:
            self.skipTest("forma_ui Python package not available")
        try:
            harness = forma_ui.HilHarness.headless(width=800, height=480, platform="HARMONY_PC")
        except forma_ui.FormaUiUnavailableError as exc:
            self.skipTest(f"native forma_uniffi cdylib unbuilt (pending-native-build): {exc}")
        harness.step_frames(1)
        snap = harness.ax_snapshot()
        self.assertIn("nodes", snap)


if __name__ == "__main__":
    unittest.main()
