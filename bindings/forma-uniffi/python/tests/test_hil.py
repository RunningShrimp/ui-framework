"""HIL automation test suite for ``forma_ui.HilHarness`` (SPEC-V3-03-AC7).

Runs under both ``pytest`` and stdlib ``python3 -m unittest``.
"""

from __future__ import annotations

import base64
import json
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from forma_ui import FormaUiError, HilHarness, PNG_MAGIC, load_native_module


class FormaFfiErrorInvalidInput(Exception):
    """Test double matching UniFFI generated ``FormaFfiError`` prefix."""


class _FakeSession:
    """In-process double preserving exact ``FormaSession`` method contracts."""

    def __init__(self) -> None:
        self.frames = 0
        self.pointers: list[tuple[str, float, float]] = []
        self.keys: list[tuple[str, bool, object]] = []
        self.ime_log: list[tuple[str, str]] = []
        self.fuic_batches: list[bytes] = []
        self.ax_nodes = [
            {
                "id": 1,
                "role": "button",
                "name": "Submit",
                "states": {"focused": False, "disabled": False},
                "rect": {"x": 20.0, "y": 40.0, "width": 100.0, "height": 32.0},
            },
            {
                "id": 2,
                "role": "text_input",
                "name": "Search",
                "states": {"focused": True, "disabled": False},
                "rect": {"x": 20.0, "y": 90.0, "width": 200.0, "height": 36.0},
            },
        ]

    def tick(self) -> dict[str, object]:
        self.frames += 1
        return {"frame_index": self.frames, "layout_passes": 1, "damage_rects": []}

    def export_ax_tree_json(self) -> str:
        return json.dumps({"focus": 2, "nodes": self.ax_nodes})

    def dispatch_pointer(self, phase: str, x: float, y: float) -> None:
        self.pointers.append((phase, x, y))

    def dispatch_key(self, key: str, pressed: bool, modifiers: object) -> None:
        self.keys.append((key, pressed, modifiers))

    def begin_composition(self) -> None:
        self.ime_log.append(("begin", ""))

    def update_composition(self, text: str) -> None:
        self.ime_log.append(("preedit", text))

    def commit_composition(self, text: str) -> None:
        self.ime_log.append(("commit", text))

    def dispatch_text_input(self, text: str) -> bool:
        self.ime_log.append(("text", text))
        return True

    def apply_fuic(self, bytes_payload: bytes) -> int:
        self.fuic_batches.append(bytes_payload)
        return 1

    def render_png(self) -> bytes:
        # Minimal deterministic PNG header + chunk bytes for harness validation.
        return PNG_MAGIC + b"\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x06\x00\x00\x00"


class HilHarnessTest(unittest.TestCase):
    def setUp(self) -> None:
        self.session = _FakeSession()
        self.native = SimpleNamespace(
            FfiPointerPhase=SimpleNamespace(DOWN="DOWN", UP="UP"),
            FfiKey=SimpleNamespace(ENTER="ENTER", TAB="TAB", ESCAPE="ESCAPE"),
            FfiModifiers=lambda **kw: kw,
        )
        self.harness = HilHarness(self.session, native_module=self.native)

    def test_click_role_keys_ime_ax_and_png(self) -> None:
        node = self.harness.click_role("button", "Submit")
        self.assertEqual(node["id"], 1)
        self.assertEqual(
            self.session.pointers,
            [("DOWN", 70.0, 56.0), ("UP", 70.0, 56.0)],
        )
        self.assertEqual(self.session.frames, 1)

        self.harness.send_key("Enter", modifiers=["ctrl", "shift"])
        self.assertEqual(len(self.session.keys), 2)
        self.assertEqual(self.session.keys[0][0], "ENTER")
        self.assertTrue(self.session.keys[0][1])
        self.assertEqual(
            self.session.keys[0][2],
            {"shift": True, "ctrl": True, "alt": False, "meta": False},
        )

        self.harness.inject_ime(preedit="ni", commit="你")
        self.assertEqual(
            self.session.ime_log,
            [("begin", ""), ("preedit", "ni"), ("commit", "你")],
        )

        matched = self.harness.assert_ax_contains("Submit")
        self.assertEqual(matched["role"], "button")

        with tempfile.TemporaryDirectory() as tmp:
            out = self.harness.export_png(Path(tmp) / "shot.png")
            self.assertTrue(out.is_file())
            self.assertTrue(out.read_bytes().startswith(PNG_MAGIC))

    def test_rejects_invalid_modifiers_missing_role_and_malformed_a2ui_jsonl(self) -> None:
        with self.assertRaises(ValueError):
            self.harness.send_key("Enter", modifiers=["hyper"])

        with self.assertRaises(ValueError):
            self.harness.send_key("K", modifiers=["ctrl"])

        with self.assertRaises(LookupError):
            self.harness.click_role("button", "NonExistent")

        with self.assertRaises(AssertionError):
            self.harness.assert_ax_contains("MissingLabel")

        with self.assertRaises(ValueError):
            self.harness.apply_a2ui_jsonl('{"op": "tick"}\n{bad-json')

        # Nothing executed on malformed batch because validation runs atomically first.
        self.assertEqual(self.session.frames, 0)

        with self.assertRaises(ValueError):
            self.harness.apply_a2ui_jsonl('{"op": "unknown_op"}')

        # Atomic validation must reject invalid base64, bool frames, or missing required keys
        # on later lines BEFORE executing line 1's `tick`.
        with self.assertRaises(ValueError):
            self.harness.apply_a2ui_jsonl('{"op": "tick"}\n{"op": "fuic_v2", "bytes_b64": "!!!"}')
        self.assertEqual(self.session.frames, 0)
        self.assertEqual(self.session.fuic_batches, [])

        with self.assertRaises(ValueError):
            self.harness.apply_a2ui_jsonl('{"op": "tick"}\n{"op": "tick", "frames": true}')
        self.assertEqual(self.session.frames, 0)

        with self.assertRaises(ValueError):
            self.harness.apply_a2ui_jsonl('{"op": "tick"}\n{"op": "key", "key": "Enter", "modifiers": ["bogus"]}')
        self.assertEqual(self.session.frames, 0)
        self.assertEqual(self.session.keys, [])

    def test_apply_a2ui_jsonl_happy_path(self) -> None:
        encoded = base64.b64encode(b"FUIC").decode("ascii")
        payload = "\n".join(
            [
                json.dumps({"op": "fuic_v2", "bytes_b64": encoded}),
                json.dumps({"op": "click", "role": "button", "name": "Submit"}),
                json.dumps({"op": "key", "key": "Enter", "modifiers": ["shift"]}),
                json.dumps({"op": "ime", "preedit": "ni", "commit": "你"}),
                json.dumps({"op": "text", "text": "ok"}),
                json.dumps({"op": "tick", "frames": 2}),
            ]
        )
        records = self.harness.apply_a2ui_jsonl(payload)
        self.assertEqual(len(records), 6)
        self.assertEqual(self.session.fuic_batches, [b"FUIC"])
        self.assertEqual(self.session.pointers, [("DOWN", 70.0, 56.0), ("UP", 70.0, 56.0)])
        self.assertEqual(len(self.session.keys), 2)
        self.assertEqual(
            self.session.ime_log,
            [("begin", ""), ("preedit", "ni"), ("commit", "你"), ("text", "ok")],
        )
        # 1 tick from click_role + 2 ticks from final tick op.
        self.assertEqual(self.session.frames, 3)

    def test_maps_ffi_error_to_forma_ui_error(self) -> None:
        def boom() -> str:
            raise FormaFfiErrorInvalidInput("bad state")

        self.session.export_ax_tree_json = boom  # type: ignore[method-assign]
        with self.assertRaises(FormaUiError):
            self.harness.ax_snapshot()

    def test_optional_real_uniffi_smoke(self) -> None:
        try:
            native = load_native_module()
        except FormaUiError as exc:
            self.skipTest(f"native UniFFI cdylib not built in this environment: {exc}")
        session = native.FormaSession(320, 240, native.FfiPlatform.HARMONY_PC)
        harness = HilHarness(session, native_module=native)
        self.assertIsInstance(harness.ax_snapshot(), dict)


if __name__ == "__main__":
    unittest.main()
