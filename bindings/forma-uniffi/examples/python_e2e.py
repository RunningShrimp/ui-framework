#!/usr/bin/env python3
"""Live Python 3 E2E test for FormaUI UniFFI bindings (ADR-019)."""

from __future__ import annotations

import json
import struct
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
PY_OUT = ROOT / "bindings" / "forma-uniffi" / "generated" / "python"
sys.path.insert(0, str(PY_OUT))

import forma_uniffi as fu  # noqa: E402


def _enc_str(buf: bytearray, text: str) -> None:
    raw = text.encode("utf-8")
    buf += struct.pack("<I", len(raw)) + raw


def _enc_opt_str(buf: bytearray, text: str | None) -> None:
    if text is None:
        buf.append(0)
    else:
        buf.append(1)
        _enc_str(buf, text)


def _encode_sample_fuic(bg: fu.FfiColor, accent: fu.FfiColor, fg: fu.FfiColor) -> bytes:
    """Encode a minimal FUIC v2 batch: View(400x300) -> Button('Run Agent', cmd=42)."""
    cmds: list[bytes] = []

    # 1. CreateNode(id=1, View, key="py-root")
    c = bytearray([0x01]) + bytearray(struct.pack("<IB", 1, 0))
    _enc_opt_str(c, "py-root")
    cmds.append(bytes(c))

    # 2. SetModifiers(id=1, Replace, [Width(400), Height(300), Padding(16), Direction(Col), Bg, AxRole(Generic)])
    c = bytearray([0x02]) + bytearray(struct.pack("<IBI", 1, 0, 6))
    c += struct.pack("<BBf", 0x01, 0, 400.0)
    c += struct.pack("<BBf", 0x02, 0, 300.0)
    c += struct.pack("<Bffff", 0x06, 16.0, 16.0, 16.0, 16.0)
    c += struct.pack("<BB", 0x09, 1)
    c += struct.pack("<BBBBBB", 0x10, 0, bg.r, bg.g, bg.b, bg.a)
    c += struct.pack("<BB", 0x50, 0)
    cmds.append(bytes(c))

    # 3. CreateNode(id=2, Button, key="py-btn")
    c = bytearray([0x01]) + bytearray(struct.pack("<IB", 2, 2))
    _enc_opt_str(c, "py-btn")
    cmds.append(bytes(c))

    # 4. SetModifiers(id=2, Replace, [Width(180), Height(48), Bg, Fg, AxRole(Button), AxName])
    c = bytearray([0x02]) + bytearray(struct.pack("<IBI", 2, 0, 6))
    c += struct.pack("<BBf", 0x01, 0, 180.0)
    c += struct.pack("<BBf", 0x02, 0, 48.0)
    c += struct.pack("<BBBBBB", 0x10, 0, accent.r, accent.g, accent.b, accent.a)
    c += struct.pack("<BBBBBB", 0x11, 0, fg.r, fg.g, fg.b, fg.a)
    c += struct.pack("<BB", 0x50, 1)
    c.append(0x51)
    _enc_str(c, "Run Agent")
    cmds.append(bytes(c))

    # 5. SetText(id=2, "Run Agent", Body=3, multiline=False)
    c = bytearray([0x03]) + bytearray(struct.pack("<I", 2))
    _enc_str(c, "Run Agent")
    c += struct.pack("<HB", 3, 0)
    cmds.append(bytes(c))

    # 6. BindCommand(id=2, cmd=42, Click=0)
    cmds.append(struct.pack("<BIQB", 0x09, 2, 42, 0))

    # 7. InsertChild(parent=1, child=2, index=None)
    cmds.append(struct.pack("<BIIB", 0x04, 1, 2, 0))

    # 8. Commit(root=1)
    cmds.append(struct.pack("<BI", 0x0A, 1))

    header = b"FUIC" + struct.pack("<BBI", 2, 0, len(cmds))
    return header + b"".join(cmds)


def _decode_command_events(data: bytes) -> list[int]:
    assert data[:4] == b"FUEV", f"invalid FUEV header: {data[:4]!r}"
    version, _flags, count = struct.unpack("<BBI", data[4:10])
    assert version == 2
    offset = 10
    cmds: list[int] = []
    for _ in range(count):
        tag = data[offset]
        offset += 1
        if tag == 0x01:
            cmds.append(struct.unpack("<Q", data[offset : offset + 8])[0])
            offset += 8
        else:
            break
    return cmds


class PythonTextMeasurer(fu.ForeignTextMeasurer):
    def __init__(self) -> None:
        self.calls = 0

    def measure_text(
        self, text: str, font_size: float, max_width: float | None
    ) -> fu.FfiSize:
        self.calls += 1
        natural_w = len(text) * font_size * 0.5
        line_h = font_size * 1.4
        if max_width is not None and natural_w > max_width > 0.0:
            lines = int((natural_w + max_width - 1e-4) // max_width)
            return fu.FfiSize(width=max_width, height=max(1, lines) * line_h)
        return fu.FfiSize(width=natural_w, height=line_h)


def default_style(**overrides) -> fu.FfiLayoutStyle:
    fields = dict(
        display=fu.FfiDisplay.FLEX,
        flex_direction=fu.FfiFlexDirection.COLUMN,
        flex_wrap=fu.FfiFlexWrap.NO_WRAP,
        justify_content=fu.FfiJustify.START,
        align_items=fu.FfiAlign.STRETCH,
        overflow=fu.FfiOverflow.VISIBLE,
        width=None,
        height=None,
        min_width=None,
        min_height=None,
        max_width=None,
        max_height=None,
        padding=fu.FfiEdgeInsets(top=0.0, right=0.0, bottom=0.0, left=0.0),
        margin=fu.FfiEdgeInsets(top=0.0, right=0.0, bottom=0.0, left=0.0),
        gap=0.0,
        flex_grow=0.0,
        flex_shrink=1.0,
    )
    fields.update(overrides)
    return fu.FfiLayoutStyle(**fields)


def main() -> None:
    version = fu.forma_uniffi_version()
    assert "+fuic-v2" in version, f"unexpected version: {version}"

    ratio = fu.contrast_ratio(
        fu.FfiColor(r=0, g=0, b=0, a=255),
        fu.FfiColor(r=255, g=255, b=255, a=255),
    )
    assert ratio >= 20.9, f"unexpected contrast ratio: {ratio}"

    ios_insets = fu.safe_area_insets(fu.FfiPlatform.IOS)
    assert ios_insets.top == 54.0 and ios_insets.bottom == 34.0

    # Layout engine with Python ForeignTextMeasurer callback
    engine = fu.FormaLayoutEngine()
    measurer = PythonTextMeasurer()
    engine.set_text_measurer(measurer)

    root = engine.create_node(
        default_style(
            width=320.0,
            height=200.0,
            padding=fu.FfiEdgeInsets(top=12.0, right=12.0, bottom=12.0, left=12.0),
        )
    )
    leaf = engine.create_text_leaf("Hello from Python!", 16.0, default_style())
    engine.insert_child(root, leaf, None)

    layouts = engine.compute_all_layouts(root, 320.0, 200.0)
    assert len(layouts) == 2
    assert measurer.calls >= 1, "expected Python ForeignTextMeasurer callback"
    leaf_layout = next(n for n in layouts if n.node_id == leaf)
    assert abs(leaf_layout.world_rect.x - 12.0) < 0.01
    assert abs(leaf_layout.world_rect.y - 12.0) < 0.01
    assert leaf_layout.rect.height > 20.0

    # Session runtime: DTCG theme + apply_fuic + pointer click + drain_events + typed key + PNG + AX JSON
    session = fu.FormaSession(400, 300, fu.FfiPlatform.LINUX_GNOME)
    dtcg = json.dumps(
        {
            "id": "dlp-py-theme",
            "name": "Python Theme",
            "color": {
                "background": {"$type": "color", "$value": "#111827"},
                "surface": {"$type": "color", "$value": "#1F2937"},
                "elevated": {"$type": "color", "$value": "#374151"},
                "text": {"$type": "color", "$value": "#F9FAFB"},
                "text_muted": {"$type": "color", "$value": "#9CA3AF"},
                "accent": {"$type": "color", "$value": "#10B981"},
                "on_accent": {"$type": "color", "$value": "#FFFFFF"},
                "danger": {"$type": "color", "$value": "#EF4444"},
                "border": {"$type": "color", "$value": "#4B5563"},
                "focus_ring": {"$type": "color", "$value": "#10B981"},
            },
        }
    )
    loaded_id = session.load_dtcg_theme_json(dtcg)
    assert loaded_id == "dlp-py-theme"
    tokens = session.resolve_tokens()
    assert (tokens.accent.r, tokens.accent.g, tokens.accent.b) == (0x10, 0xB9, 0x81)

    fuic = _encode_sample_fuic(tokens.background, tokens.accent, tokens.on_accent)
    session.apply_fuic(fuic)
    r0 = session.tick()
    assert r0.frame_index == 0 and r0.layout_passes >= 1

    session.dispatch_pointer(fu.FfiPointerPhase.DOWN, 60.0, 40.0)
    session.dispatch_pointer(fu.FfiPointerPhase.UP, 60.0, 40.0)
    session.dispatch_key(
        fu.FfiKey.TAB,
        True,
        fu.FfiModifiers(shift=False, ctrl=False, alt=False, meta=False),
    )
    _ = session.tick()
    fired_cmds = _decode_command_events(session.drain_events())
    assert fired_cmds == [42], f"unexpected commands: {fired_cmds}"

    png = session.render_png()
    assert png[:8] == b"\x89PNG\r\n\x1a\n", "invalid PNG magic bytes"

    ax = json.loads(session.export_ax_tree_json())
    assert any(n["name"] == "Run Agent" for n in ax["nodes"]), f"AX missing button: {ax}"

    print(
        f"python_e2e OK: version={version}, contrast={ratio:.2f}, "
        f"measurer_calls={measurer.calls}, png_bytes={len(png)}, "
        f"ax_nodes={len(ax['nodes'])}, commands={fired_cmds}"
    )


if __name__ == "__main__":
    main()
