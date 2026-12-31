//! Forma-TS hand-maintained `FUIC` v2 / `FUEV` v2 binary codec.
//!
//! Consumes generated discriminant tables and protocol constants from `generated_ir.js`
//! (`globalThis.FormaIR`, with CJS `require("./generated_ir.js")` fallback), attaches
//! `FuicBatch` and `decodeEvents` onto `FormaIR`, and keeps wire bytes identical to
//! `crates/forma-runtime/src/ir.rs`.

(function (root) {
  "use strict";

  const BaseIR = (function resolveBaseIR() {
    if (root.FormaIR) return root.FormaIR;
    if (typeof require === "function") {
      const loaded = require("./generated_ir.js");
      if (loaded) {
        if (!root.FormaIR) root.FormaIR = loaded;
        return loaded;
      }
      if (root.FormaIR) return root.FormaIR;
    }
    throw new Error("FormaIR constants are not loaded; load generated_ir.js before ir_codec.js");
  })();

  const {
    FUIC_MAGIC,
    FUIC_VERSION,
    FUIC_FLAGS_DEFAULT,
    FUIC_HEADER_LEN,
    FUEV_MAGIC,
    FUEV_VERSION,
    FUEV_FLAGS_DEFAULT,
    FUEV_HEADER_LEN,
    ALL_AX_STATES_MASK,
    MAX_WHEN_STATE_DEPTH,
    MAX_GRID_TRACKS,
    MIN_EVT_BYTES,
    CMD_TAG,
    EVENT_TAG,
    MODIFIER_OP,
    MODIFIER_MODE,
    OVERLAY_OP,
    DRAG_OP,
  } = BaseIR;

  function utf8Encode(str) {
    const s = String(str);
    const out = [];
    for (let i = 0; i < s.length; i += 1) {
      let code = s.charCodeAt(i);
      if (code < 0x80) {
        out.push(code);
      } else if (code < 0x800) {
        out.push(0xc0 | (code >> 6), 0x80 | (code & 0x3f));
      } else if (code >= 0xd800 && code <= 0xdbff && i + 1 < s.length) {
        const next = s.charCodeAt(i + 1);
        if (next >= 0xdc00 && next <= 0xdfff) {
          code = 0x10000 + (((code - 0xd800) << 10) | (next - 0xdc00));
          i += 1;
          out.push(
            0xf0 | (code >> 18),
            0x80 | ((code >> 12) & 0x3f),
            0x80 | ((code >> 6) & 0x3f),
            0x80 | (code & 0x3f)
          );
        } else {
          out.push(0xef, 0xbf, 0xbd);
        }
      } else {
        out.push(0xe0 | (code >> 12), 0x80 | ((code >> 6) & 0x3f), 0x80 | (code & 0x3f));
      }
    }
    return out;
  }

  function requireFinite(value, field) {
    if (typeof value !== "number" || !Number.isFinite(value)) {
      throw new RangeError(field + " must be finite, got " + value);
    }
    return value;
  }

  function requireNonNegFinite(value, field) {
    const v = requireFinite(value, field);
    if (v < 0) {
      throw new RangeError(field + " must be non-negative, got " + v);
    }
    return v;
  }

  function requirePosFinite(value, field) {
    const v = requireFinite(value, field);
    if (v <= 0) {
      throw new RangeError(field + " must be positive, got " + v);
    }
    return v;
  }

  function requireOpacity(value, field) {
    const v = requireFinite(value, field);
    if (v < 0 || v > 1) {
      throw new RangeError(field + " out of range [0, 1]: " + v);
    }
    return v;
  }

  function requireU8(value, field) {
    if (typeof value !== "number" || !Number.isInteger(value) || value < 0 || value > 0xff) {
      throw new RangeError(field + " must be u8, got " + value);
    }
    return value;
  }

  function requireU16(value, field) {
    if (typeof value !== "number" || !Number.isInteger(value) || value < 0 || value > 0xffff) {
      throw new RangeError(field + " must be u16, got " + value);
    }
    return value;
  }

  function requireI16(value, field) {
    if (typeof value !== "number" || !Number.isInteger(value) || value < -0x8000 || value > 0x7fff) {
      throw new RangeError(field + " must be i16, got " + value);
    }
    return value;
  }

  function requireU32(value, field) {
    if (typeof value !== "number" || !Number.isInteger(value) || value < 0 || value > 0xffffffff) {
      throw new RangeError(field + " must be u32, got " + value);
    }
    return value;
  }

  function requireTextRole(value) {
    const v = requireU16(value, "role_discriminant");
    if (v > 6) {
      throw new RangeError("invalid TextRole discriminant " + v);
    }
    return v;
  }

  function requireAxStates(bits, field) {
    const v = requireU16(bits, field);
    if ((v & ~ALL_AX_STATES_MASK) !== 0) {
      throw new RangeError("invalid AxStates reserved bits in 0x" + v.toString(16));
    }
    return v;
  }

  function encodeInsets(w, insets, prefix) {
    w.f32(requireNonNegFinite(insets.top, prefix + ".top"));
    w.f32(requireNonNegFinite(insets.right, prefix + ".right"));
    w.f32(requireNonNegFinite(insets.bottom, prefix + ".bottom"));
    w.f32(requireNonNegFinite(insets.left, prefix + ".left"));
  }

  function encodeRadii(w, radii, prefix) {
    if (!radii || radii.length !== 4) {
      throw new RangeError(prefix + " must be a 4-element number tuple");
    }
    for (let i = 0; i < 4; i += 1) {
      w.f32(requireNonNegFinite(radii[i], prefix + "[" + i + "]"));
    }
  }

  function encodeRect(w, rect) {
    w.f32(requireFinite(rect.x, "rect.x"));
    w.f32(requireFinite(rect.y, "rect.y"));
    w.f32(requireNonNegFinite(rect.width, "rect.width"));
    w.f32(requireNonNegFinite(rect.height, "rect.height"));
  }

  function encodeSizeSpec(w, spec) {
    if (!spec || typeof spec !== "object") {
      throw new TypeError("SizeSpec must be an object");
    }
    if (spec.kind === "Fixed") {
      w.u8(0);
      w.f32(requireNonNegFinite(spec.value, "size.fixed"));
    } else if (spec.kind === "Percent") {
      w.u8(1);
      w.f32(requireNonNegFinite(spec.value, "size.percent"));
    } else if (spec.kind === "Auto") {
      w.u8(2);
    } else {
      throw new RangeError("invalid SizeSpec kind: " + spec.kind);
    }
  }

  function encodeColor(w, color) {
    if (!color || typeof color !== "object") {
      throw new TypeError("ColorSpec must be an object");
    }
    if (color.kind === "Literal") {
      w.u8(0);
      w.bytes4(color.rgba, "color.rgba");
    } else if (color.kind === "Role") {
      w.u8(1);
      w.u8(requireU8(color.role, "color.role"));
      if (color.fallback === null || color.fallback === undefined) {
        w.u8(0);
      } else {
        w.u8(1);
        w.bytes4(color.fallback, "color.fallback");
      }
    } else {
      throw new RangeError("invalid ColorSpec kind: " + color.kind);
    }
  }

  function encodeEnvOverride(w, ov) {
    if (!ov || typeof ov !== "object") {
      throw new TypeError("EnvOverride must be an object");
    }
    switch (ov.kind) {
      case "ColorScheme":
        w.u8(0);
        w.u8(requireU8(ov.value, "env.color_scheme"));
        break;
      case "ContrastMode":
        w.u8(1);
        w.u8(requireU8(ov.value, "env.contrast_mode"));
        break;
      case "Density":
        w.u8(2);
        w.u8(requireU8(ov.value, "env.density"));
        break;
      case "StylePackageId":
        w.u8(3);
        w.str(ov.value);
        break;
      case "TextScale":
        w.u8(4);
        w.f32(requirePosFinite(ov.value, "env.text_scale"));
        break;
      case "Locale":
        w.u8(5);
        w.str(ov.value);
        break;
      case "Custom":
        w.u8(6);
        w.str(ov.key);
        w.str(ov.value);
        break;
      default:
        throw new RangeError("invalid EnvOverride kind: " + ov.kind);
    }
  }

  function encodeSceneItem(w, item) {
    if (!item || typeof item !== "object") {
      throw new TypeError("SceneItem must be an object");
    }
    switch (item.kind) {
      case "Rect":
        w.u8(0);
        encodeRect(w, item.rect);
        w.bytes4(item.rgba, "rect.rgba");
        w.opt(item.clip, encodeRect);
        break;
      case "Path": {
        const cmds = item.commands || [];
        w.u8(1);
        w.u32(requireU32(cmds.length, "path.commands.length"));
        for (let i = 0; i < cmds.length; i += 1) {
          const c = cmds[i];
          switch (c.cmd) {
            case "MoveTo":
              w.u8(0);
              w.f32(requireFinite(c.x, "path.x"));
              w.f32(requireFinite(c.y, "path.y"));
              break;
            case "LineTo":
              w.u8(1);
              w.f32(requireFinite(c.x, "path.x"));
              w.f32(requireFinite(c.y, "path.y"));
              break;
            case "QuadTo":
              w.u8(2);
              w.f32(requireFinite(c.cx, "path.cx"));
              w.f32(requireFinite(c.cy, "path.cy"));
              w.f32(requireFinite(c.x, "path.x"));
              w.f32(requireFinite(c.y, "path.y"));
              break;
            case "CubicTo":
              w.u8(3);
              w.f32(requireFinite(c.c1x, "path.c1x"));
              w.f32(requireFinite(c.c1y, "path.c1y"));
              w.f32(requireFinite(c.c2x, "path.c2x"));
              w.f32(requireFinite(c.c2y, "path.c2y"));
              w.f32(requireFinite(c.x, "path.x"));
              w.f32(requireFinite(c.y, "path.y"));
              break;
            case "Close":
              w.u8(4);
              break;
            default:
              throw new RangeError("invalid PathCommand: " + c.cmd);
          }
        }
        w.bytes4(item.rgba, "path.rgba");
        w.opt(item.clip, encodeRect);
        break;
      }
      case "RoundedRect":
        w.u8(2);
        encodeRect(w, item.rect);
        encodeRadii(w, item.radii, "radii");
        if (item.fill.kind === "Solid") {
          w.u8(0);
          w.bytes4(item.fill.rgba, "fill.rgba");
        } else if (item.fill.kind === "LinearGradient") {
          const stops = item.fill.stops || [];
          w.u8(1);
          w.f32(requireFinite(item.fill.start[0], "grad.start.x"));
          w.f32(requireFinite(item.fill.start[1], "grad.start.y"));
          w.f32(requireFinite(item.fill.end[0], "grad.end.x"));
          w.f32(requireFinite(item.fill.end[1], "grad.end.y"));
          w.u32(requireU32(stops.length, "grad.stops.length"));
          for (let i = 0; i < stops.length; i += 1) {
            w.f32(requireFinite(stops[i][0], "grad.stop"));
            w.bytes4(stops[i][1], "grad.stop.rgba");
          }
        } else if (item.fill.kind === "RadialGradient") {
          const stops = item.fill.stops || [];
          w.u8(2);
          w.f32(requireFinite(item.fill.center[0], "grad.center.x"));
          w.f32(requireFinite(item.fill.center[1], "grad.center.y"));
          w.f32(requireNonNegFinite(item.fill.radius, "grad.radius"));
          w.u32(requireU32(stops.length, "grad.stops.length"));
          for (let i = 0; i < stops.length; i += 1) {
            w.f32(requireFinite(stops[i][0], "grad.stop"));
            w.bytes4(stops[i][1], "grad.stop.rgba");
          }
        } else {
          throw new RangeError("invalid Paint kind: " + item.fill.kind);
        }
        w.opt(item.border, function (bw, b) {
          bw.f32(requireNonNegFinite(b.width, "stroke.width"));
          bw.bytes4(b.color, "stroke.color");
        });
        w.opt(item.clip, encodeRect);
        break;
      case "BoxShadow":
        w.u8(3);
        encodeRect(w, item.rect);
        encodeRadii(w, item.radii, "radii");
        w.bytes4(item.color, "shadow.color");
        w.f32(requireNonNegFinite(item.blur, "shadow.blur"));
        w.f32(requireFinite(item.spread, "shadow.spread"));
        w.f32(requireFinite(item.offset[0], "shadow.offset.x"));
        w.f32(requireFinite(item.offset[1], "shadow.offset.y"));
        w.opt(item.clip, encodeRect);
        break;
      case "BackdropBlur":
        w.u8(4);
        encodeRect(w, item.rect);
        encodeRadii(w, item.radii, "radii");
        w.f32(requireNonNegFinite(item.sigma, "blur.sigma"));
        w.bytes4(item.tint, "blur.tint");
        w.opt(item.clip, encodeRect);
        break;
      case "Image": {
        const width = requireU32(item.width, "image.width");
        const height = requireU32(item.height, "image.height");
        const rgba = item.rgba;
        const expected = width * height * 4;
        if (!rgba || rgba.length !== expected) {
          throw new RangeError(
            "ImageBuffer size mismatch: expected " + expected + " bytes"
          );
        }
        w.u8(5);
        encodeRect(w, item.rect);
        w.u32(width);
        w.u32(height);
        w.u32(rgba.length);
        w.rawBytes(rgba);
        w.u64(item.contentId, "image.contentId");
        w.u8(requireU8(item.fit, "image.fit"));
        encodeRadii(w, item.radii, "radii");
        w.opt(item.clip, encodeRect);
        break;
      }
      case "PushLayer":
        w.u8(6);
        w.opt(item.clip, function (cw, c) {
          encodeRect(cw, c.rect);
          encodeRadii(cw, c.radii, "clip.radii");
        });
        w.f32(requireOpacity(item.opacity, "layer.opacity"));
        if (!item.transform || item.transform.length !== 6) {
          throw new RangeError("PushLayer transform must have 6 finite numbers");
        }
        for (let i = 0; i < 6; i += 1) {
          w.f64(requireFinite(item.transform[i], "transform[" + i + "]"));
        }
        break;
      case "PopLayer":
        w.u8(7);
        break;
      default:
        throw new RangeError("invalid SceneItem kind: " + item.kind);
    }
  }

  function encodeGridTracks(w, tracks, label) {
    if (!Array.isArray(tracks)) {
      throw new TypeError(label + " must be an array");
    }
    if (tracks.length > MAX_GRID_TRACKS) {
      throw new RangeError(
        label + " len " + tracks.length + " exceeds MAX_GRID_TRACKS (" + MAX_GRID_TRACKS + ")"
      );
    }
    w.u16(tracks.length);
    for (let i = 0; i < tracks.length; i += 1) {
      const t = tracks[i];
      if (!t || typeof t !== "object" || typeof t.kind !== "string") {
        throw new TypeError(label + "[" + i + "] must be a GridTrack object");
      }
      if (t.kind === "Px") {
        w.u8(0);
        w.f32(requireNonNegFinite(t.value, "grid.track.px"));
      } else if (t.kind === "Percent") {
        w.u8(1);
        w.f32(requireNonNegFinite(t.value, "grid.track.percent"));
      } else if (t.kind === "Fr") {
        w.u8(2);
        w.f32(requireNonNegFinite(t.value, "grid.track.fr"));
      } else if (t.kind === "Auto") {
        w.u8(3);
      } else if (t.kind === "MinContent") {
        w.u8(4);
      } else if (t.kind === "MaxContent") {
        w.u8(5);
      } else {
        throw new RangeError("invalid GridTrack kind '" + t.kind + "'");
      }
    }
  }

  function encodeGridSpec(w, op) {
    const autoFlow = requireU8(op.autoFlow == null ? 0 : op.autoFlow, "grid.autoFlow");
    if (autoFlow > 3) {
      throw new RangeError("invalid GridAutoFlow discriminant " + autoFlow);
    }
    w.u8(autoFlow);
    encodeGridTracks(w, op.columns || [], "grid.columns");
    encodeGridTracks(w, op.rows || [], "grid.rows");
  }

  function encodeModifierOp(w, op, depth) {
    if (!op || typeof op !== "object") {
      throw new TypeError("ModifierOp must be an object");
    }
    switch (op.op) {
      case "Width":
        w.u8(MODIFIER_OP.Width);
        encodeSizeSpec(w, op.value);
        break;
      case "Height":
        w.u8(MODIFIER_OP.Height);
        encodeSizeSpec(w, op.value);
        break;
      case "MinSize":
        w.u8(MODIFIER_OP.MinSize);
        encodeSizeSpec(w, op.width);
        encodeSizeSpec(w, op.height);
        break;
      case "MaxSize":
        w.u8(MODIFIER_OP.MaxSize);
        encodeSizeSpec(w, op.width);
        encodeSizeSpec(w, op.height);
        break;
      case "AspectRatio":
        w.u8(MODIFIER_OP.AspectRatio);
        w.f32(requirePosFinite(op.value, "aspect_ratio"));
        break;
      case "Padding":
        w.u8(MODIFIER_OP.Padding);
        encodeInsets(w, op.value, "padding");
        break;
      case "Margin":
        w.u8(MODIFIER_OP.Margin);
        encodeInsets(w, op.value, "margin");
        break;
      case "Gap":
        w.u8(MODIFIER_OP.Gap);
        w.f32(requireNonNegFinite(op.value, "gap"));
        break;
      case "Direction":
        w.u8(MODIFIER_OP.Direction);
        w.u8(requireU8(op.value, "direction"));
        break;
      case "Flex":
        w.u8(MODIFIER_OP.Flex);
        w.opt(op.grow, function (fw, v) {
          fw.f32(requireNonNegFinite(v, "flex_grow"));
        });
        w.opt(op.shrink, function (fw, v) {
          fw.f32(requireNonNegFinite(v, "flex_shrink"));
        });
        w.opt(op.basis, encodeSizeSpec);
        w.opt(op.wrap, function (fw, v) {
          fw.bool(v);
        });
        break;
      case "Align":
        w.u8(MODIFIER_OP.Align);
        w.opt(op.items, function (aw, v) {
          aw.u8(requireU8(v, "align.items"));
        });
        w.opt(op.justify, function (aw, v) {
          aw.u8(requireU8(v, "align.justify"));
        });
        w.opt(op.alignSelf, function (aw, v) {
          aw.u8(requireU8(v, "align.alignSelf"));
        });
        break;
      case "Scroll":
        w.u8(MODIFIER_OP.Scroll);
        w.u8(requireU8(op.axis, "scroll.axis"));
        w.opt(op.offset, function (sw, v) {
          sw.f32(requireFinite(v, "scroll.offset"));
        });
        break;
      case "ZIndex":
        w.u8(MODIFIER_OP.ZIndex);
        w.i16(requireI16(op.value, "z_index"));
        break;
      case "ContentClamp":
        w.u8(MODIFIER_OP.ContentClamp);
        w.u16(requireU16(op.maxCh, "content_clamp.max_ch"));
        break;
      case "Grid":
        w.u8(MODIFIER_OP.Grid);
        encodeGridSpec(w, op);
        break;
      case "Background":
        w.u8(MODIFIER_OP.Background);
        encodeColor(w, op.value);
        break;
      case "Foreground":
        w.u8(MODIFIER_OP.Foreground);
        encodeColor(w, op.value);
        break;
      case "Surface":
        w.u8(MODIFIER_OP.Surface);
        w.u8(requireU8(op.value, "surface"));
        break;
      case "Border":
        w.u8(MODIFIER_OP.Border);
        w.f32(requireNonNegFinite(op.width, "border.width"));
        encodeColor(w, op.color);
        break;
      case "CornerRadius":
        w.u8(MODIFIER_OP.CornerRadius);
        if (op.kind === "Explicit") {
          w.u8(0);
          encodeRadii(w, op.radii, "radii");
        } else if (op.kind === "Concentric") {
          w.u8(1);
          w.f32(requireNonNegFinite(op.minRadius, "concentric.min_radius"));
        } else {
          throw new RangeError("invalid RadiusSpec kind: " + op.kind);
        }
        break;
      case "Shadow":
        w.u8(MODIFIER_OP.Shadow);
        w.bytes4(op.color, "shadow.color");
        w.f32(requireNonNegFinite(op.blur, "shadow.blur"));
        w.f32(requireNonNegFinite(op.spread, "shadow.spread"));
        w.f32(requireFinite(op.offset[0], "shadow.offset.x"));
        w.f32(requireFinite(op.offset[1], "shadow.offset.y"));
        break;
      case "Opacity":
        w.u8(MODIFIER_OP.Opacity);
        w.f32(requireOpacity(op.value, "opacity"));
        break;
      case "Clip":
        w.u8(MODIFIER_OP.Clip);
        w.u8(requireU8(op.value, "clip"));
        break;
      case "WhenState": {
        const nextDepth = depth + 1;
        if (nextDepth > MAX_WHEN_STATE_DEPTH) {
          throw new RangeError(
            "WhenState nesting depth " + nextDepth + " exceeds MAX_WHEN_STATE_DEPTH (" + MAX_WHEN_STATE_DEPTH + ")"
          );
        }
        const subOps = op.ops || [];
        w.u8(MODIFIER_OP.WhenState);
        w.u8(requireU8(op.state, "when_state.state"));
        w.u32(requireU32(subOps.length, "when_state.ops.length"));
        for (let i = 0; i < subOps.length; i += 1) {
          encodeModifierOp(w, subOps[i], nextDepth);
        }
        break;
      }
      case "Command":
        w.u8(MODIFIER_OP.Command);
        w.u64(op.id, "command.id");
        break;
      case "BindCallback":
        w.u8(MODIFIER_OP.BindCallback);
        w.u8(requireU8(op.event, "bind_callback.event"));
        w.u32(requireU32(op.id, "bind_callback.id"));
        break;
      case "Drag":
        w.u8(MODIFIER_OP.Drag);
        w.u8(requireU8(op.axis, "drag.axis"));
        w.f32(requireNonNegFinite(op.thresholdDp, "drag.threshold_dp"));
        w.opt(op.command, function (dw, c) {
          dw.u64(c, "drag.command");
        });
        w.opt(op.callback, function (dw, cb) {
          dw.u32(requireU32(cb, "drag.callback"));
        });
        break;
      case "Gesture":
        w.u8(MODIFIER_OP.Gesture);
        switch (op.kind) {
          case "Tap":
            w.u8(0);
            break;
          case "DoubleTap":
            w.u8(1);
            break;
          case "LongPress":
            w.u8(2);
            break;
          case "Drag":
            w.u8(3);
            w.u8(requireU8(op.axis, "gesture.drag.axis"));
            w.f32(requireNonNegFinite(op.thresholdDp, "gesture.drag.threshold_dp"));
            break;
          case "EdgeSwipe":
            w.u8(4);
            w.u8(requireU8(op.edge, "gesture.edge_swipe.edge"));
            w.f32(requireNonNegFinite(op.zoneDp, "gesture.edge_swipe.zone_dp"));
            break;
          case "Pinch":
            w.u8(5);
            break;
          case "Pan":
            w.u8(6);
            break;
          default:
            throw new RangeError("invalid GestureKind: " + op.kind);
        }
        w.u32(requireU32(op.callback, "gesture.callback"));
        break;
      case "Shortcut":
        w.u8(MODIFIER_OP.Shortcut);
        w.bool(op.primary);
        w.bool(op.shift);
        w.bool(op.alt);
        w.u8(requireU8(op.key, "shortcut.key"));
        w.u64(op.command, "shortcut.command");
        break;
      case "ActionIntent":
        w.u8(MODIFIER_OP.ActionIntent);
        w.u8(requireU8(op.value, "action_intent"));
        break;
      case "AgentAction":
        w.u8(MODIFIER_OP.AgentAction);
        w.str(op.name);
        w.str(op.description);
        w.u8(requireU8(op.risk, "agent_action.risk"));
        break;
      case "Cursor":
        w.u8(MODIFIER_OP.Cursor);
        w.u8(requireU8(op.value, "cursor"));
        break;
      case "HitSlop":
        w.u8(MODIFIER_OP.HitSlop);
        encodeInsets(w, op.value, "hit_slop");
        break;
      case "Transition":
        w.u8(MODIFIER_OP.Transition);
        if (op.kind === "Spring") {
          w.u8(0);
          w.u16(requireU16(op.propertyMask, "transition.propertyMask"));
          w.u16(requireU16(op.dampingMilli, "transition.dampingMilli"));
          w.u16(requireU16(op.stiffness, "transition.stiffness"));
        } else if (op.kind === "LinearMs") {
          w.u8(1);
          w.u16(requireU16(op.propertyMask, "transition.propertyMask"));
          w.u16(requireU16(op.durationMs, "transition.durationMs"));
        } else {
          throw new RangeError("invalid ModifierTransition kind: " + op.kind);
        }
        break;
      case "AxRole":
        w.u8(MODIFIER_OP.AxRole);
        w.u8(requireU8(op.value, "ax_role"));
        break;
      case "AxName":
        w.u8(MODIFIER_OP.AxName);
        w.str(op.value);
        break;
      case "AxStates":
        w.u8(MODIFIER_OP.AxStates);
        w.u16(requireAxStates(op.set, "ax_states.set"));
        w.u16(requireAxStates(op.clear, "ax_states.clear"));
        break;
      case "AxLive":
        w.u8(MODIFIER_OP.AxLive);
        w.u8(requireU8(op.value, "ax_live"));
        break;
      case "FocusOrder":
        w.u8(MODIFIER_OP.FocusOrder);
        w.i16(requireI16(op.value, "focus_order"));
        break;
      case "Focusable":
        w.u8(MODIFIER_OP.Focusable);
        w.bool(op.value);
        break;
      case "FocusTrap":
        w.u8(MODIFIER_OP.FocusTrap);
        w.bool(op.value);
        break;
      case "EnvOverride":
        w.u8(MODIFIER_OP.EnvOverride);
        encodeEnvOverride(w, op.value);
        break;
      case "CustomPaint":
        w.u8(MODIFIER_OP.CustomPaint);
        if (op.kind === "Static") {
          const items = op.items || [];
          w.u8(0);
          w.u32(requireU32(items.length, "custom_paint.items.length"));
          for (let i = 0; i < items.length; i += 1) {
            encodeSceneItem(w, items[i]);
          }
        } else if (op.kind === "DynamicRef") {
          w.u8(1);
          w.u32(requireU32(op.callback, "custom_paint.callback"));
        } else {
          throw new RangeError("invalid CustomPaintSpec kind: " + op.kind);
        }
        break;
      default:
        throw new RangeError("unknown ModifierOp: " + op.op);
    }
  }

  /** Deterministic little-endian `FUIC` v2 command batch encoder matching `ir.rs`. */
  class FuicBatch {
    constructor() {
      this.bytes = new Uint8Array(256);
      this.view = new DataView(this.bytes.buffer);
      this.pos = FUIC_HEADER_LEN;
      this.count = 0;
    }

    ensure(extra) {
      if (this.pos + extra <= this.bytes.length) return;
      let cap = this.bytes.length;
      while (cap < this.pos + extra) cap *= 2;
      const next = new Uint8Array(cap);
      next.set(this.bytes);
      this.bytes = next;
      this.view = new DataView(next.buffer);
    }

    u8(v) {
      this.ensure(1);
      this.bytes[this.pos++] = v & 0xff;
    }

    bool(v) {
      this.u8(v ? 1 : 0);
    }

    i16(v) {
      this.ensure(2);
      this.view.setInt16(this.pos, v, true);
      this.pos += 2;
    }

    u16(v) {
      this.ensure(2);
      this.view.setUint16(this.pos, v, true);
      this.pos += 2;
    }

    u32(v) {
      this.ensure(4);
      this.view.setUint32(this.pos, v >>> 0, true);
      this.pos += 4;
    }

    u64(v, field) {
      if (typeof BigInt === "function" && typeof v === "bigint") {
        const zero = BigInt(0);
        const maxU64 = (BigInt(1) << BigInt(64)) - BigInt(1);
        if (v < zero || v > maxU64) {
          throw new RangeError((field || "u64") + " out of u64 range");
        }
        const mask = BigInt(0xffffffff);
        const lo = Number(v & mask);
        const hi = Number((v >> BigInt(32)) & mask);
        this.u32(lo);
        this.u32(hi);
        return;
      }
      if (typeof v !== "number" || !Number.isInteger(v) || v < 0 || v > Number.MAX_SAFE_INTEGER) {
        throw new RangeError((field || "u64") + " must be a safe non-negative integer or bigint");
      }
      const lo = v >>> 0;
      const hi = Math.floor(v / 0x100000000) >>> 0;
      this.u32(lo);
      this.u32(hi);
    }

    f32(v) {
      this.ensure(4);
      this.view.setFloat32(this.pos, v, true);
      this.pos += 4;
    }

    f64(v) {
      this.ensure(8);
      this.view.setFloat64(this.pos, v, true);
      this.pos += 8;
    }

    bytes4(rgba, field) {
      if (!rgba || rgba.length !== 4) {
        throw new RangeError((field || "bytes4") + " must be a 4-byte RGBA array");
      }
      this.ensure(4);
      this.bytes[this.pos++] = requireU8(rgba[0], "rgba[0]");
      this.bytes[this.pos++] = requireU8(rgba[1], "rgba[1]");
      this.bytes[this.pos++] = requireU8(rgba[2], "rgba[2]");
      this.bytes[this.pos++] = requireU8(rgba[3], "rgba[3]");
    }

    rawBytes(src) {
      this.ensure(src.length);
      for (let i = 0; i < src.length; i += 1) {
        this.bytes[this.pos + i] = src[i] & 0xff;
      }
      this.pos += src.length;
    }

    str(s) {
      const encoded = utf8Encode(s);
      this.u32(encoded.length);
      this.rawBytes(encoded);
    }

    opt(value, fn) {
      if (value === null || value === undefined) {
        this.u8(0);
      } else {
        this.u8(1);
        fn(this, value);
      }
    }

    createNode(id, kind, key) {
      this.u8(CMD_TAG.CreateNode);
      this.u32(requireU32(id, "node.id"));
      this.u8(requireU8(kind, "node.kind"));
      this.opt(key, function (w, k) {
        w.str(k);
      });
      this.count += 1;
      return this;
    }

    setModifiers(id, mode, ops) {
      const list = ops || [];
      this.u8(CMD_TAG.SetModifiers);
      this.u32(requireU32(id, "node.id"));
      const m = requireU8(mode, "modifiers.mode");
      if (m !== MODIFIER_MODE.Replace && m !== MODIFIER_MODE.Append) {
        throw new RangeError("invalid ModifierMode byte " + m);
      }
      this.u8(m);
      this.u32(requireU32(list.length, "modifiers.ops.length"));
      for (let i = 0; i < list.length; i += 1) {
        encodeModifierOp(this, list[i], 0);
      }
      this.count += 1;
      return this;
    }

    setText(id, text, roleDiscriminant, multiline) {
      this.u8(CMD_TAG.SetText);
      this.u32(requireU32(id, "node.id"));
      this.str(text);
      this.u16(requireTextRole(roleDiscriminant));
      this.bool(multiline);
      this.count += 1;
      return this;
    }

    insertChild(parent, child, index) {
      this.u8(CMD_TAG.InsertChild);
      this.u32(requireU32(parent, "parent"));
      this.u32(requireU32(child, "child"));
      this.opt(index, function (w, idx) {
        w.u32(requireU32(idx, "index"));
      });
      this.count += 1;
      return this;
    }

    removeSubtree(id) {
      this.u8(CMD_TAG.RemoveSubtree);
      this.u32(requireU32(id, "node.id"));
      this.count += 1;
      return this;
    }

    overlayOpen(id, kind, anchor, dismissOnOutside, modalScrim) {
      this.u8(CMD_TAG.OverlayOp);
      this.u32(requireU32(id, "overlay.id"));
      this.u8(OVERLAY_OP.Open);
      this.u8(requireU8(kind, "overlay.kind"));
      this.opt(anchor, function (w, a) {
        w.u32(requireU32(a, "overlay.anchor"));
      });
      this.bool(dismissOnOutside);
      this.bool(modalScrim);
      this.count += 1;
      return this;
    }

    overlayClose(id) {
      this.u8(CMD_TAG.OverlayOp);
      this.u32(requireU32(id, "overlay.id"));
      this.u8(OVERLAY_OP.Close);
      this.count += 1;
      return this;
    }

    dragBegin(id, pointerX, pointerY) {
      this.u8(CMD_TAG.DragOp);
      this.u32(requireU32(id, "drag.id"));
      this.u8(DRAG_OP.Begin);
      this.f32(requireFinite(pointerX, "drag.pointer_x"));
      this.f32(requireFinite(pointerY, "drag.pointer_y"));
      this.count += 1;
      return this;
    }

    dragUpdate(id, dx, dy) {
      this.u8(CMD_TAG.DragOp);
      this.u32(requireU32(id, "drag.id"));
      this.u8(DRAG_OP.Update);
      this.f32(requireFinite(dx, "drag.dx"));
      this.f32(requireFinite(dy, "drag.dy"));
      this.count += 1;
      return this;
    }

    dragEnd(id) {
      this.u8(CMD_TAG.DragOp);
      this.u32(requireU32(id, "drag.id"));
      this.u8(DRAG_OP.End);
      this.count += 1;
      return this;
    }

    dragCancel(id) {
      this.u8(CMD_TAG.DragOp);
      this.u32(requireU32(id, "drag.id"));
      this.u8(DRAG_OP.Cancel);
      this.count += 1;
      return this;
    }

    setEnv(id, overrides) {
      const list = overrides || [];
      this.u8(CMD_TAG.SetEnv);
      this.u32(requireU32(id, "env.id"));
      this.u32(requireU32(list.length, "env.overrides.length"));
      for (let i = 0; i < list.length; i += 1) {
        encodeEnvOverride(this, list[i]);
      }
      this.count += 1;
      return this;
    }

    bindCommand(id, command, event) {
      this.u8(CMD_TAG.BindCommand);
      this.u32(requireU32(id, "node.id"));
      this.u64(command, "command");
      this.u8(requireU8(event, "event"));
      this.count += 1;
      return this;
    }

    commit(rootId) {
      this.u8(CMD_TAG.Commit);
      this.u32(requireU32(rootId, "root"));
      this.count += 1;
      return this;
    }

    finish() {
      this.bytes[0] = FUIC_MAGIC[0];
      this.bytes[1] = FUIC_MAGIC[1];
      this.bytes[2] = FUIC_MAGIC[2];
      this.bytes[3] = FUIC_MAGIC[3];
      this.bytes[4] = FUIC_VERSION;
      this.bytes[5] = FUIC_FLAGS_DEFAULT;
      this.view.setUint32(6, this.count >>> 0, true);
      return this.bytes.buffer.slice(0, this.pos);
    }
  }

  /** Strictly decode a `FUEV` v2 event frame into `UiEvent[]`. */
  function decodeEvents(buffer) {
    let view;
    let byteLen;
    if (buffer instanceof ArrayBuffer) {
      view = new DataView(buffer);
      byteLen = buffer.byteLength;
    } else if (ArrayBuffer.isView(buffer)) {
      view = new DataView(buffer.buffer, buffer.byteOffset, buffer.byteLength);
      byteLen = buffer.byteLength;
    } else {
      throw new TypeError("decodeEvents expects an ArrayBuffer");
    }
    if (byteLen < FUEV_HEADER_LEN) {
      throw new RangeError("unexpected end of FUEV v2 header");
    }
    for (let i = 0; i < 4; i += 1) {
      if (view.getUint8(i) !== FUEV_MAGIC[i]) {
        throw new RangeError("invalid FUEV v2 magic");
      }
    }
    const version = view.getUint8(4);
    if (version !== FUEV_VERSION) {
      throw new RangeError("unsupported FUEV version " + version + ", expected " + FUEV_VERSION);
    }
    const flags = view.getUint8(5);
    if (flags !== FUEV_FLAGS_DEFAULT) {
      throw new RangeError("unsupported FUEV v2 flags 0x" + flags.toString(16));
    }
    const count = view.getUint32(6, true);
    let pos = FUEV_HEADER_LEN;
    const maxPossible = Math.floor((byteLen - pos) / MIN_EVT_BYTES);
    if (count > maxPossible) {
      throw new RangeError(
        "FUEV v2 item count " + count + " exceeds remaining payload capacity " + maxPossible
      );
    }

    function ensure(n) {
      if (pos + n > byteLen) {
        throw new RangeError("unexpected end of FUEV v2 frame");
      }
    }

    function readU8() {
      ensure(1);
      const v = view.getUint8(pos);
      pos += 1;
      return v;
    }

    function readU32() {
      ensure(4);
      const v = view.getUint32(pos, true);
      pos += 4;
      return v;
    }

    function readU64() {
      ensure(8);
      const lo = view.getUint32(pos, true);
      const hi = view.getUint32(pos + 4, true);
      pos += 8;
      // Number.MAX_SAFE_INTEGER === 0x1FFFFF * 0x100000000 + 0xFFFFFFFF (2^53 - 1).
      if (hi === 0) return lo;
      if (hi <= 0x1fffff) return hi * 0x100000000 + lo;
      if (typeof BigInt === "function") {
        return (BigInt(hi) << BigInt(32)) | BigInt(lo);
      }
      throw new RangeError(
        "FUEV v2 u64 value exceeds Number.MAX_SAFE_INTEGER and BigInt is unavailable"
      );
    }

    function readF32(field) {
      ensure(4);
      const v = view.getFloat32(pos, true);
      pos += 4;
      if (!Number.isFinite(v)) {
        throw new RangeError(field + " must be finite, got " + v);
      }
      return v;
    }

    const events = [];
    for (let i = 0; i < count; i += 1) {
      const tag = readU8();
      switch (tag) {
        case EVENT_TAG.Command:
          events.push({ tag: "Command", command: readU64() });
          break;
        case EVENT_TAG.Callback:
          events.push({ tag: "Callback", callback: readU32() });
          break;
        case EVENT_TAG.Drag: {
          const node = readU32();
          const phase = readU8();
          if (phase > 3) {
            throw new RangeError("invalid Drag event phase " + phase);
          }
          const dx = readF32("drag.event.dx");
          const dy = readF32("drag.event.dy");
          events.push({ tag: "Drag", node: node, phase: phase, dx: dx, dy: dy });
          break;
        }
        case EVENT_TAG.OverlayClosed:
          events.push({ tag: "OverlayClosed", node: readU32() });
          break;
        case EVENT_TAG.KeyShortcut:
          events.push({ tag: "KeyShortcut", command: readU64() });
          break;
        default:
          throw new RangeError("unknown UiEvent tag 0x" + tag.toString(16));
      }
    }
    if (pos !== byteLen) {
      throw new RangeError("trailing bytes in FUEV v2: " + (byteLen - pos));
    }
    return events;
  }

  const FormaIR = Object.freeze(
    Object.assign({}, BaseIR, {
      FuicBatch: FuicBatch,
      decodeEvents: decodeEvents,
    })
  );

  root.FormaIR = FormaIR;
  if (typeof module === "object" && module.exports) {
    module.exports = FormaIR;
  }
})(typeof globalThis !== "undefined" ? globalThis : this);
