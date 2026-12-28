"""FormaUI Python UniFFI wrapper and HIL automation harness (ADR-019 / SPEC-V3-03-R5).

All reactive state, layout, rendering, and accessibility truth stays inside the Rust
``FormaSession`` SSOT. This module only provides ergonomic Python helpers for tests and HIL runs.
"""

from __future__ import annotations

import base64
import json
import os
from pathlib import Path
from typing import Any, Mapping, Sequence

PNG_MAGIC = b"\x89PNG\r\n\x1a\n"

# Mirrors `FfiKey` variants in `bindings/forma-uniffi/src/types.rs`.
_KEY_NAME_MAP: dict[str, str] = {
    "tab": "TAB",
    "enter": "ENTER",
    "return": "ENTER",
    "space": "SPACE",
    "escape": "ESCAPE",
    "esc": "ESCAPE",
    "arrowup": "ARROW_UP",
    "arrow_up": "ARROW_UP",
    "up": "ARROW_UP",
    "arrowdown": "ARROW_DOWN",
    "arrow_down": "ARROW_DOWN",
    "down": "ARROW_DOWN",
    "arrowleft": "ARROW_LEFT",
    "arrow_left": "ARROW_LEFT",
    "left": "ARROW_LEFT",
    "arrowright": "ARROW_RIGHT",
    "arrow_right": "ARROW_RIGHT",
    "right": "ARROW_RIGHT",
    "home": "HOME",
    "end": "END",
    "backspace": "BACKSPACE",
    "delete": "DELETE",
    "del": "DELETE",
}

_VALID_MODIFIERS = frozenset({"shift", "ctrl", "alt", "meta"})
_ALLOWED_A2UI_OPS = frozenset({"fuic_v2", "fuic", "click", "key", "ime", "text", "tick"})


class FormaUiError(RuntimeError):
    """Base Python exception raised for invalid HIL inputs or wrapped native errors."""


class FormaUiUnavailableError(FormaUiError):
    """Raised when the compiled UniFFI ``forma_uniffi`` module is not installed."""


def load_native_module() -> Any:
    """Import the generated UniFFI Python module lazily."""
    for mod_name in ("forma_ui._native", "forma_uniffi"):
        try:
            return __import__(mod_name, fromlist=["*"])
        except ImportError:
            continue
    raise FormaUiUnavailableError(
        "forma_uniffi Python module is not built. Build with `maturin develop` "
        "or generate bindings via `cargo run -p forma-uniffi --features cli --bin uniffi-bindgen`."
    )


def _normalize_modifiers(
    modifiers: Sequence[str] | Mapping[str, bool],
    native: Any,
) -> Any:
    flags = {"shift": False, "ctrl": False, "alt": False, "meta": False}
    if isinstance(modifiers, Mapping):
        for raw_key, enabled in modifiers.items():
            key = str(raw_key).strip().lower()
            if key not in _VALID_MODIFIERS:
                raise ValueError(f"Unsupported modifier: {raw_key!r}")
            if not isinstance(enabled, bool):
                raise ValueError(f"Modifier {raw_key!r} must be a bool, got {type(enabled).__name__}")
            flags[key] = enabled
    else:
        for raw_key in modifiers:
            key = str(raw_key).strip().lower()
            if key not in _VALID_MODIFIERS:
                raise ValueError(f"Unsupported modifier: {raw_key!r}")
            flags[key] = True

    mod_cls = getattr(native, "FfiModifiers", None) if native is not None else None
    if mod_cls is not None:
        return mod_cls(**flags)
    return flags


def _resolve_key(name: str, native: Any) -> Any:
    normalized = name.strip().lower()
    enum_member = _KEY_NAME_MAP.get(normalized)
    if enum_member is None:
        supported = ", ".join(sorted({"tab", "enter", "space", "escape", "up", "down", "left", "right", "home", "end", "backspace", "delete"}))
        raise ValueError(f"Unsupported FfiKey {name!r}; supported keys: {supported}")
    key_cls = getattr(native, "FfiKey", None) if native is not None else None
    if key_cls is not None:
        return getattr(key_cls, enum_member)
    return enum_member


def _pointer_phase(phase_name: str, native: Any) -> Any:
    phase_cls = getattr(native, "FfiPointerPhase", None) if native is not None else None
    if phase_cls is not None:
        return getattr(phase_cls, phase_name)
    return phase_name


def _call_session(fn: Any, *args: Any, **kwargs: Any) -> Any:
    """Invoke a ``FormaSession`` method while surfacing ``FormaFfiError`` cleanly as ``FormaUiError``."""
    try:
        return fn(*args, **kwargs)
    except (ValueError, LookupError, AssertionError, FormaUiError):
        raise
    except Exception as exc:
        if type(exc).__name__.startswith("FormaFfiError"):
            raise FormaUiError(str(exc)) from exc
        raise


class HilHarness:
    """Ergonomic HIL test harness delegating 100% of state/layout/rendering to ``FormaSession``."""

    def __init__(self, session: Any, native_module: Any = None) -> None:
        self.session = session
        self._native = native_module

    @classmethod
    def headless(
        cls,
        width: int = 1280,
        height: int = 720,
        platform: str = "HARMONY_PC",
    ) -> "HilHarness":
        """Create a headless ``FormaSession`` using the compiled UniFFI native module."""
        native = load_native_module()
        plat = getattr(native.FfiPlatform, platform)
        session = native.FormaSession(width, height, plat)
        return cls(session=session, native_module=native)

    def step_frames(self, n: int = 1) -> list[Any]:
        """Advance the deterministic P0-P7 frame loop by ``n`` frames."""
        if not isinstance(n, int) or n < 1:
            raise ValueError(f"step_frames requires integer n >= 1, got {n!r}")
        return [_call_session(self.session.tick) for _ in range(n)]

    def ax_snapshot(self) -> dict[str, Any]:
        """Return the parsed accessibility tree snapshot JSON from Rust."""
        raw = _call_session(self.session.export_ax_tree_json)
        data = json.loads(raw)
        if not isinstance(data, dict) or not isinstance(data.get("nodes"), list):
            raise FormaUiError("AX tree snapshot JSON missing 'nodes' list")
        return data

    def click_role(self, role: str, name: str) -> dict[str, Any]:
        """Locate a node by ``(role, name)`` in the AX tree and click its center."""
        target_role = role.strip().lower()
        snapshot = self.ax_snapshot()
        matches = [
            node
            for node in snapshot["nodes"]
            if str(node.get("role", "")).lower() == target_role and node.get("name") == name
        ]
        if not matches:
            raise LookupError(f"No AX node found with role={role!r} and name={name!r}")
        node = matches[0]
        rect = node.get("rect")
        if not isinstance(rect, dict):
            raise FormaUiError(f"AX node ({role!r}, {name!r}) has no computed layout rect")
        cx = float(rect["x"]) + float(rect["width"]) / 2.0
        cy = float(rect["y"]) + float(rect["height"]) / 2.0
        _call_session(self.session.dispatch_pointer, _pointer_phase("DOWN", self._native), cx, cy)
        _call_session(self.session.dispatch_pointer, _pointer_phase("UP", self._native), cx, cy)
        self.step_frames(1)
        return node

    def send_key(
        self,
        name: str,
        modifiers: Sequence[str] | Mapping[str, bool] = (),
    ) -> None:
        """Send a validated key press + release via ``FormaSession.dispatch_key``."""
        key = _resolve_key(name, self._native)
        mods = _normalize_modifiers(modifiers, self._native)
        _call_session(self.session.dispatch_key, key, True, mods)
        _call_session(self.session.dispatch_key, key, False, mods)

    def inject_ime(self, preedit: str | None = None, commit: str | None = None) -> None:
        """Drive IME composition through ``FormaSession`` composition APIs."""
        if preedit is None and commit is None:
            raise ValueError("inject_ime requires preedit and/or commit text")
        if preedit is not None:
            _call_session(self.session.begin_composition)
            _call_session(self.session.update_composition, preedit)
        if commit is not None:
            _call_session(self.session.commit_composition, commit)

    def assert_ax_contains(self, text: str) -> dict[str, Any]:
        """Assert that at least one node in the AX tree contains ``text`` in its name."""
        snapshot = self.ax_snapshot()
        for node in snapshot["nodes"]:
            node_name = str(node.get("name", ""))
            if text in node_name:
                return node
        names = [str(n.get("name", "")) for n in snapshot["nodes"]]
        raise AssertionError(f"Expected text {text!r} in AX tree; saw names={names!r}")

    def apply_a2ui_jsonl(self, payload: str) -> list[dict[str, Any]]:
        """Validate all A2UI JSONL records atomically before dispatching to ``FormaSession``."""
        if not isinstance(payload, str):
            raise ValueError("apply_a2ui_jsonl expects a str payload")

        parsed: list[dict[str, Any]] = []
        for lineno, raw_line in enumerate(payload.splitlines(), start=1):
            line = raw_line.strip()
            if not line:
                continue
            try:
                record = json.loads(line)
            except json.JSONDecodeError as exc:
                raise ValueError(f"Malformed A2UI JSONL at line {lineno}: {exc}") from exc
            if not isinstance(record, dict):
                raise ValueError(f"A2UI JSONL line {lineno} must be a JSON object")
            op = record.get("op")
            if not isinstance(op, str) or op not in _ALLOWED_A2UI_OPS:
                raise ValueError(
                    f"A2UI JSONL line {lineno} has unsupported op {op!r}; allowed={sorted(_ALLOWED_A2UI_OPS)}"
                )
            parsed.append(record)

        for record in parsed:
            op = record["op"]
            if op in ("fuic", "fuic_v2"):
                encoded = record.get("bytes_b64")
                if not isinstance(encoded, str):
                    raise ValueError(f"A2UI op {op!r} requires string field 'bytes_b64'")
                raw_bytes = base64.b64decode(encoded, validate=True)
                _call_session(self.session.apply_fuic, raw_bytes)
            elif op == "click":
                self.click_role(str(record["role"]), str(record["name"]))
            elif op == "key":
                self.send_key(str(record["key"]), record.get("modifiers", ()))
            elif op == "ime":
                self.inject_ime(preedit=record.get("preedit"), commit=record.get("commit"))
            elif op == "text":
                _call_session(self.session.dispatch_text_input, str(record["text"]))
            elif op == "tick":
                self.step_frames(int(record.get("frames", 1)))

        return parsed

    def export_png(self, path: str | os.PathLike[str]) -> Path:
        """Render and atomically write a verified PNG snapshot from Rust."""
        data = bytes(_call_session(self.session.render_png))
        if not data.startswith(PNG_MAGIC) or len(data) <= len(PNG_MAGIC):
            raise FormaUiError("render_png returned invalid or empty PNG bytes")
        out_path = Path(path)
        out_path.parent.mkdir(parents=True, exist_ok=True)
        tmp_path = out_path.with_suffix(out_path.suffix + ".tmp")
        tmp_path.write_bytes(data)
        tmp_path.replace(out_path)
        return out_path


__all__ = [
    "FormaUiError",
    "FormaUiUnavailableError",
    "HilHarness",
    "PNG_MAGIC",
    "load_native_module",
]
