#!/usr/bin/env python3
"""Live Python 3 E2E test for FormaUI UniFFI bindings (ADR-019)."""

from __future__ import annotations

import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
PY_OUT = ROOT / "bindings" / "forma-uniffi" / "generated" / "python"
sys.path.insert(0, str(PY_OUT))

import forma_uniffi as fu  # noqa: E402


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
    assert "+fuic-v1" in version, f"unexpected version: {version}"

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

    # Session runtime: DTCG theme + mount + click + fired_actions + PNG + AX JSON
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

    view = fu.FfiViewNode(
        kind=fu.FfiViewNodeKind.VIEW,
        key="py-root",
        text=None,
        role="generic",
        accessible_name="",
        action_name=None,
        style=default_style(
            width=400.0,
            height=300.0,
            padding=fu.FfiEdgeInsets(top=16.0, right=16.0, bottom=16.0, left=16.0),
            gap=10.0,
        ),
        background=tokens.background,
        foreground=None,
        disabled=False,
        checked=False,
        selected=False,
        children=[
            fu.FfiViewNode(
                kind=fu.FfiViewNodeKind.BUTTON,
                key="py-btn",
                text="Run Agent",
                role="button",
                accessible_name="Run Agent",
                action_name="run_agent",
                style=default_style(),
                background=tokens.accent,
                foreground=tokens.on_accent,
                disabled=False,
                checked=False,
                selected=False,
                children=[],
            )
        ],
    )
    session.mount_view_tree(view)
    r0 = session.tick()
    assert r0.frame_index == 0 and r0.layout_passes >= 1

    center = session.action_center("run_agent")
    assert center is not None, "expected run_agent center"
    session.dispatch_pointer(fu.FfiPointerPhase.DOWN, center.x, center.y)
    session.dispatch_pointer(fu.FfiPointerPhase.UP, center.x, center.y)
    r1 = session.tick()
    assert r1.fired_actions == ["run_agent"], f"unexpected actions: {r1.fired_actions}"

    png = session.render_png()
    assert png[:8] == b"\x89PNG\r\n\x1a\n", "invalid PNG magic bytes"

    ax = json.loads(session.export_ax_tree_json())
    assert any(n["name"] == "Run Agent" for n in ax["nodes"]), f"AX missing button: {ax}"

    print(
        f"python_e2e OK: version={version}, contrast={ratio:.2f}, "
        f"measurer_calls={measurer.calls}, png_bytes={len(png)}, "
        f"ax_nodes={len(ax['nodes'])}, fired={r1.fired_actions}"
    )


if __name__ == "__main__":
    main()
