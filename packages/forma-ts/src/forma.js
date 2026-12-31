//! Forma-TS 运行时核心(SSOT:`packages/forma-ts/src/forma.js`,ADR-024 / SPEC-V2-02 / SPEC-V2-04)。
//!
//! - 全部协议常量与枚举映射来自生成的 `generated_ir.js`,编解码器来自 `ir_codec.js`
//!   (统一挂载至 `globalThis.FormaIR`),零手写重复枚举表。
//! - 响应式(`signal`/`memo`/`computed`/`effect`/`createRoot`)为纯 JS Push-Pull DAG
//!   (QuickJS / Node / Web 同构),每次 `signal.set` 先调用 `forma.checkWriteGuard()`
//!   (若宿主提供),强制 `MAX_REACTIVE_DEPTH = 64` 熔断并回滚信号与下游 `memo` 缓存。
//! - 声明式渲染(`h`/`column`/`row`/`stack`/`scroll`/`text`/`title`/`caption`/`button`/
//!   `input`/`checkbox`/`radio`/`Modifier`/`mount`/`defineView`/`app`)将整批变更编码为单个
//!   `FUIC` v2 `ArrayBuffer`,经 `forma.submitBatch(buf)` 提交至 `UiCommandExecutor`。
//! - 事件回传(`dispatchEvents`/`dispatchActions`)从 `forma.drainEvents()` 解码 `FUEV` v2
//!   帧并分发 `Callback` / `Command` / `KeyShortcut` / `Drag` / `OverlayClosed` 处理器。
//! - 键控 diff 使用 `Map`/`Set`(杜绝 `{}` 原型链键名碰撞)。

(function (global) {
  "use strict";

  // -------------------------------------------------------------------------
  // 加载单一真相源 generated_ir.js + ir_codec.js(Node/CJS 自动 require,QuickJS/浏览器预加载)
  // -------------------------------------------------------------------------
  const IR = (function resolveFormaIR() {
    if (global.FormaIR && typeof global.FormaIR.FuicBatch === "function") {
      return global.FormaIR;
    }
    if (typeof require === "function") {
      if (!global.FormaIR) {
        const base = require("./generated_ir.js");
        if (base && !global.FormaIR) global.FormaIR = base;
      }
      if (!global.FormaIR || typeof global.FormaIR.FuicBatch !== "function") {
        const codec = require("./ir_codec.js");
        if (codec) {
          global.FormaIR = codec;
          return codec;
        }
      }
      if (global.FormaIR && typeof global.FormaIR.FuicBatch === "function") {
        return global.FormaIR;
      }
    }
    throw new Error(
      "FormaIR codec is not loaded; load generated_ir.js and ir_codec.js before forma.js"
    );
  })();

  // -------------------------------------------------------------------------
  // 从 IR 冻结枚举表动态派生名称查找表(零手写数字枚举副本)
  // -------------------------------------------------------------------------
  function buildLookup(table, aliases) {
    const map = new Map();
    const keys = Object.keys(table);
    for (let i = 0; i < keys.length; i += 1) {
      const k = keys[i];
      const val = table[k];
      const snake = k.replace(/([a-z0-9])([A-Z])/g, "$1_$2").toLowerCase();
      const camel = k.charAt(0).toLowerCase() + k.slice(1);
      const compact = snake.replace(/_/g, "");
      map.set(k, val);
      map.set(k.toLowerCase(), val);
      map.set(snake, val);
      map.set(camel, val);
      map.set(compact, val);
    }
    if (aliases) {
      const aliasKeys = Object.keys(aliases);
      for (let j = 0; j < aliasKeys.length; j += 1) {
        const ak = aliasKeys[j];
        const target = aliases[ak];
        if (!Object.prototype.hasOwnProperty.call(table, target)) {
          throw new Error("invalid alias target '" + target + "'");
        }
        map.set(ak, table[target]);
        map.set(ak.toLowerCase(), table[target]);
      }
    }
    return map;
  }

  const NODE_KIND_MAP = buildLookup(IR.NODE_KIND);
  const OVERLAY_KIND_MAP = buildLookup(IR.OVERLAY_KIND);
  const ICON_ID_MAP = buildLookup(IR.ICON_ID);
  const ROLE_MAP = buildLookup(IR.ROLE, { input: "TextInput" });
  const COLOR_ROLE_MAP = buildLookup(IR.COLOR_ROLE);
  const COLOR_ROLE_COUNT = Object.keys(IR.COLOR_ROLE).length;
  const SURFACE_MAP = buildLookup(IR.SURFACE_ROLE);
  const INTENT_MAP = buildLookup(IR.ACTION_INTENT);
  const RISK_MAP = buildLookup(IR.RISK_TIER, { reversible: "ReversibleMutation" });
  const TEXT_ROLE_MAP = buildLookup(IR.TEXT_ROLE);
  const KEY_MAP = buildLookup(IR.KEY);
  const DIRECTION_MAP = buildLookup(IR.LAYOUT_DIRECTION);
  const ALIGN_MAP = buildLookup(IR.LAYOUT_ALIGN);
  const JUSTIFY_MAP = buildLookup(IR.LAYOUT_JUSTIFY);
  const GRID_AUTO_FLOW_MAP = buildLookup(IR.GRID_AUTO_FLOW);
  const SCROLL_AXIS_MAP = buildLookup(IR.SCROLL_AXIS);
  const CLIP_SHAPE_MAP = buildLookup(IR.CLIP_SHAPE);
  const VISUAL_STATE_MAP = buildLookup(IR.VISUAL_STATE);
  const CALLBACK_EVENT_MAP = buildLookup(IR.CALLBACK_EVENT);
  const GESTURE_AXIS_MAP = buildLookup(IR.GESTURE_AXIS);
  const EDGE_MAP = buildLookup(IR.EDGE);
  const CURSOR_MAP = buildLookup(IR.CURSOR_KIND);
  const LIVE_REGION_MAP = buildLookup(IR.LIVE_REGION);
  const COLOR_SCHEME_MAP = buildLookup(IR.COLOR_SCHEME);
  const CONTRAST_MODE_MAP = buildLookup(IR.CONTRAST_MODE);
  const DENSITY_MAP = buildLookup(IR.DENSITY);

  function resolveEnum(map, value, label) {
    if (typeof value === "number" && Number.isInteger(value)) {
      let valid = false;
      map.forEach(function (v) {
        if (v === value) valid = true;
      });
      if (!valid) throw new RangeError("invalid " + label + " value: " + value);
      return value;
    }
    if (typeof value === "string") {
      const hit = map.get(value);
      if (hit !== undefined) return hit;
    }
    throw new RangeError("unknown " + label + " '" + value + "'");
  }

  function validateAxStates(bits) {
    if (typeof bits !== "number" || !Number.isInteger(bits) || bits < 0 || bits > 0xffff) {
      throw new RangeError("axStates must be a u16 integer, got " + bits);
    }
    if ((bits & ~IR.ALL_AX_STATES_MASK) !== 0) {
      throw new RangeError("invalid AxStates reserved bits in 0x" + bits.toString(16));
    }
    return bits;
  }

  function toSizeSpec(value) {
    if (value && typeof value === "object" && typeof value.kind === "string") {
      return value;
    }
    if (value === "auto" || value == null) {
      return { kind: "Auto" };
    }
    if (typeof value === "string" && value.endsWith("%")) {
      const pct = Number(value.slice(0, -1));
      if (!Number.isFinite(pct) || pct < 0) {
        throw new RangeError("invalid percent size '" + value + "'");
      }
      return { kind: "Percent", value: pct };
    }
    if (typeof value === "number" && Number.isFinite(value) && value >= 0) {
      return { kind: "Fixed", value: value };
    }
    throw new RangeError("invalid size value: " + value);
  }

  function normalizeInsets(value) {
    if (typeof value === "number") {
      return { top: value, right: value, bottom: value, left: value };
    }
    if (value && typeof value === "object") {
      return {
        top: value.top == null ? 0 : value.top,
        right: value.right == null ? 0 : value.right,
        bottom: value.bottom == null ? 0 : value.bottom,
        left: value.left == null ? 0 : value.left,
      };
    }
    throw new RangeError("insets must be a number or {top,right,bottom,left}");
  }

  function normalizeRadii(value) {
    if (typeof value === "number") {
      return [value, value, value, value];
    }
    if (Array.isArray(value) && value.length === 4) {
      return [value[0], value[1], value[2], value[3]];
    }
    throw new RangeError("cornerRadius must be a number or 4-element tuple");
  }

  function toColorSpec(spec) {
    if (spec && typeof spec === "object" && !Array.isArray(spec) && typeof spec.kind === "string") {
      if (spec.kind === "Role" && typeof spec.role === "string") {
        return {
          kind: "Role",
          role: resolveEnum(COLOR_ROLE_MAP, spec.role, "color role"),
          fallback: spec.fallback == null ? null : spec.fallback,
        };
      }
      return spec;
    }
    if (Array.isArray(spec) && spec.length === 4) {
      return { kind: "Literal", rgba: [spec[0], spec[1], spec[2], spec[3]] };
    }
    if (typeof spec === "string") {
      return {
        kind: "Role",
        role: resolveEnum(COLOR_ROLE_MAP, spec, "color role"),
        fallback: null,
      };
    }
    if (typeof spec === "number") {
      if (!Number.isInteger(spec) || spec < 0 || spec >= COLOR_ROLE_COUNT) {
        throw new RangeError(
          "color role index out of range 0.." + (COLOR_ROLE_COUNT - 1) + ": " + spec
        );
      }
      return { kind: "Role", role: spec, fallback: null };
    }
    throw new RangeError("invalid color spec: " + spec);
  }

  function normalizeEnvOverride(ov) {
    if (!ov || typeof ov !== "object" || typeof ov.kind !== "string") {
      throw new TypeError("envOverride requires { kind, value }");
    }
    switch (ov.kind) {
      case "ColorScheme":
      case "colorScheme":
      case "color_scheme":
        return { kind: "ColorScheme", value: resolveEnum(COLOR_SCHEME_MAP, ov.value, "colorScheme") };
      case "ContrastMode":
      case "contrastMode":
      case "contrast_mode":
        return { kind: "ContrastMode", value: resolveEnum(CONTRAST_MODE_MAP, ov.value, "contrastMode") };
      case "Density":
      case "density":
        return { kind: "Density", value: resolveEnum(DENSITY_MAP, ov.value, "density") };
      case "StylePackageId":
      case "stylePackageId":
      case "style_package_id":
        return { kind: "StylePackageId", value: String(ov.value) };
      case "TextScale":
      case "textScale":
      case "text_scale":
        return { kind: "TextScale", value: ov.value };
      case "Locale":
      case "locale":
        return { kind: "Locale", value: String(ov.value) };
      case "Custom":
      case "custom":
        return { kind: "Custom", key: String(ov.key), value: String(ov.value) };
      default:
        throw new RangeError("unknown EnvOverride kind '" + ov.kind + "'");
    }
  }

  function resolveClip(value) {
    if (value === true) return IR.CLIP_SHAPE.Rect;
    if (value === false || value == null) return IR.CLIP_SHAPE.None;
    return resolveEnum(CLIP_SHAPE_MAP, value, "clip shape");
  }

  function normalizeGestureOp(spec, callbackId) {
    if (!spec || typeof spec !== "object") {
      throw new TypeError("gesture requires an object spec");
    }
    const rawKind = String(spec.kind || "Tap").toLowerCase().replace(/_/g, "");
    const cb = callbackId != null ? callbackId : spec.callback;
    if (rawKind === "tap") return { op: "Gesture", kind: "Tap", callback: cb };
    if (rawKind === "doubletap") return { op: "Gesture", kind: "DoubleTap", callback: cb };
    if (rawKind === "longpress") return { op: "Gesture", kind: "LongPress", callback: cb };
    if (rawKind === "pinch") return { op: "Gesture", kind: "Pinch", callback: cb };
    if (rawKind === "pan") return { op: "Gesture", kind: "Pan", callback: cb };
    if (rawKind === "drag") {
      return {
        op: "Gesture",
        kind: "Drag",
        axis: resolveEnum(GESTURE_AXIS_MAP, spec.axis == null ? "Free" : spec.axis, "gesture axis"),
        thresholdDp: spec.thresholdDp == null ? 0 : spec.thresholdDp,
        callback: cb,
      };
    }
    if (rawKind === "edgeswipe") {
      return {
        op: "Gesture",
        kind: "EdgeSwipe",
        edge: resolveEnum(EDGE_MAP, spec.edge == null ? "Leading" : spec.edge, "edge"),
        zoneDp: spec.zoneDp == null ? 24 : spec.zoneDp,
        callback: cb,
      };
    }
    throw new RangeError("unknown gesture kind '" + spec.kind + "'");
  }

  function normalizeTransitionOp(spec) {
    if (!spec || typeof spec !== "object") {
      throw new TypeError("transition requires an object spec");
    }
    const mask = spec.propertyMask == null ? 0xffff : spec.propertyMask;
    const rawKind = String(spec.kind || "Spring").toLowerCase().replace(/_/g, "");
    if (rawKind === "spring") {
      return {
        op: "Transition",
        kind: "Spring",
        propertyMask: mask,
        dampingMilli: spec.dampingMilli == null ? 800 : spec.dampingMilli,
        stiffness: spec.stiffness == null ? 300 : spec.stiffness,
      };
    }
    if (rawKind === "linearms" || rawKind === "linear") {
      return {
        op: "Transition",
        kind: "LinearMs",
        propertyMask: mask,
        durationMs: spec.durationMs == null ? 200 : spec.durationMs,
      };
    }
    throw new RangeError("unknown transition kind '" + spec.kind + "'");
  }

  function normalizeCustomPaintOp(itemsOrCallback) {
    if (Array.isArray(itemsOrCallback)) {
      return { op: "CustomPaint", kind: "Static", items: itemsOrCallback.slice() };
    }
    if (typeof itemsOrCallback === "number") {
      return { op: "CustomPaint", kind: "DynamicRef", callback: itemsOrCallback };
    }
    if (itemsOrCallback && typeof itemsOrCallback === "object" && typeof itemsOrCallback.kind === "string") {
      if (itemsOrCallback.kind === "Static") {
        return { op: "CustomPaint", kind: "Static", items: (itemsOrCallback.items || []).slice() };
      }
      if (itemsOrCallback.kind === "DynamicRef") {
        return { op: "CustomPaint", kind: "DynamicRef", callback: itemsOrCallback.callback };
      }
    }
    throw new TypeError("customPaint expects SceneItem[] or callback id");
  }

  function checkWhenStateDepth(ops, depth) {
    for (let i = 0; i < ops.length; i += 1) {
      if (ops[i] && ops[i].op === "WhenState") {
        const nextDepth = depth + 1;
        if (nextDepth > IR.MAX_WHEN_STATE_DEPTH) {
          throw new RangeError(
            "WhenState nesting depth " + nextDepth + " exceeds MAX_WHEN_STATE_DEPTH (" + IR.MAX_WHEN_STATE_DEPTH + ")"
          );
        }
        checkWhenStateDepth(ops[i].ops || [], nextDepth);
      }
    }
  }

  // -------------------------------------------------------------------------
  // Modifier 不可变值构造器(覆盖全部 8 类 ModifierOp)
  // -------------------------------------------------------------------------
  class Modifier {
    constructor(ops, bindings) {
      this._ops = ops ? ops.slice() : [];
      this._bindings = bindings ? bindings.slice() : [];
    }

    static new() {
      return new Modifier([], []);
    }

    _with(op) {
      const next = this._ops.slice();
      next.push(op);
      return new Modifier(next, this._bindings);
    }

    _withBinding(binding) {
      const nextBindings = this._bindings.slice();
      nextBindings.push(binding);
      return new Modifier(this._ops, nextBindings);
    }

    toOps() {
      return this._ops.slice();
    }

    get ops() {
      return this._ops.slice();
    }

    merge(other) {
      if (!other) return this;
      const otherOps = other instanceof Modifier ? other._ops : other;
      const otherBindings = other instanceof Modifier ? other._bindings : [];
      return new Modifier(this._ops.concat(otherOps), this._bindings.concat(otherBindings));
    }

    append(other) {
      return this.merge(other);
    }

    // --- 1. 布局 ---
    width(v) { return this._with({ op: "Width", value: toSizeSpec(v) }); }
    widthPercent(p) { return this._with({ op: "Width", value: { kind: "Percent", value: p } }); }
    widthAuto() { return this._with({ op: "Width", value: { kind: "Auto" } }); }
    height(v) { return this._with({ op: "Height", value: toSizeSpec(v) }); }
    heightPercent(p) { return this._with({ op: "Height", value: { kind: "Percent", value: p } }); }
    heightAuto() { return this._with({ op: "Height", value: { kind: "Auto" } }); }
    size(w, h) { return this.width(w).height(h); }
    minSize(w, h) { return this._with({ op: "MinSize", width: toSizeSpec(w), height: toSizeSpec(h) }); }
    maxSize(w, h) { return this._with({ op: "MaxSize", width: toSizeSpec(w), height: toSizeSpec(h) }); }
    aspectRatio(r) { return this._with({ op: "AspectRatio", value: r }); }
    padding(v) { return this._with({ op: "Padding", value: normalizeInsets(v) }); }
    margin(v) { return this._with({ op: "Margin", value: normalizeInsets(v) }); }
    gap(v) { return this._with({ op: "Gap", value: v }); }
    direction(dir) { return this._with({ op: "Direction", value: resolveEnum(DIRECTION_MAP, dir, "direction") }); }
    flex(opts) {
      const o = opts || {};
      return this._with({
        op: "Flex",
        grow: o.grow == null ? null : o.grow,
        shrink: o.shrink == null ? null : o.shrink,
        basis: o.basis == null ? null : toSizeSpec(o.basis),
        wrap: o.wrap == null ? null : Boolean(o.wrap),
      });
    }
    flexGrow(g) { return this.flex({ grow: g }); }
    flexShrink(s) { return this.flex({ shrink: s }); }
    align(opts) {
      const o = opts || {};
      return this._with({
        op: "Align",
        items: o.items == null ? null : resolveEnum(ALIGN_MAP, o.items, "align"),
        justify: o.justify == null ? null : resolveEnum(JUSTIFY_MAP, o.justify, "justify"),
        alignSelf: o.alignSelf == null ? null : resolveEnum(ALIGN_MAP, o.alignSelf, "alignSelf"),
      });
    }
    scroll(axis, offset) {
      return this._with({
        op: "Scroll",
        axis: resolveEnum(SCROLL_AXIS_MAP, axis == null ? "Vertical" : axis, "scroll axis"),
        offset: offset == null ? null : offset,
      });
    }
    zIndex(z) { return this._with({ op: "ZIndex", value: z }); }
    contentClamp(maxCh) { return this._with({ op: "ContentClamp", maxCh: maxCh }); }
    grid(spec) {
      const s = spec || {};
      return this._with({
        op: "Grid",
        columns: normalizeGridTracks(s.columns || []),
        rows: normalizeGridTracks(s.rows || []),
        autoFlow: resolveEnum(GRID_AUTO_FLOW_MAP, s.autoFlow == null ? "Row" : s.autoFlow, "grid autoFlow"),
      });
    }

    // --- 2. 视觉 ---
    background(color) { return this._with({ op: "Background", value: toColorSpec(color) }); }
    foreground(color) { return this._with({ op: "Foreground", value: toColorSpec(color) }); }
    surface(role) { return this._with({ op: "Surface", value: resolveEnum(SURFACE_MAP, role, "surface") }); }
    border(width, color) { return this._with({ op: "Border", width: width, color: toColorSpec(color) }); }
    cornerRadius(r) { return this._with({ op: "CornerRadius", kind: "Explicit", radii: normalizeRadii(r) }); }
    concentricRadius(minRadius) { return this._with({ op: "CornerRadius", kind: "Concentric", minRadius: minRadius }); }
    shadow(spec) {
      const s = spec || {};
      return this._with({
        op: "Shadow",
        color: s.color || [0, 0, 0, 64],
        blur: s.blur == null ? 0 : s.blur,
        spread: s.spread == null ? 0 : s.spread,
        offset: s.offset || [0, 0],
      });
    }
    opacity(v) { return this._with({ op: "Opacity", value: v }); }
    clip(shape) { return this._with({ op: "Clip", value: resolveClip(shape) }); }

    // --- 3. 状态选择器 ---
    whenState(state, modOrFn) {
      const resolvedState = resolveEnum(VISUAL_STATE_MAP, state, "visual state");
      const subMod = typeof modOrFn === "function" ? modOrFn(Modifier.new()) : modOrFn;
      if (subMod instanceof Modifier && subMod._bindings.length > 0) {
        throw new Error(
          "Modifier.whenState cannot contain event/command/callback bindings; attach handlers on the base Modifier"
        );
      }
      const subOps = subMod instanceof Modifier ? subMod._ops : (Array.isArray(subMod) ? subMod : []);
      const op = { op: "WhenState", state: resolvedState, ops: subOps.slice() };
      checkWhenStateDepth([op], 0);
      return this._with(op);
    }

    // --- 4. 输入 / 命令 / 快捷键 / 拖拽 / 手势 / AgentAction ---
    command(id, handler) {
      const next = this._with({ op: "Command", id: id });
      return typeof handler === "function"
        ? next._withBinding({ kind: "command", id: id, fn: handler })
        : next;
    }
    bindCallback(event, id) {
      return this._with({
        op: "BindCallback",
        event: resolveEnum(CALLBACK_EVENT_MAP, event, "callback event"),
        id: id,
      });
    }
    on(event, fnOrId) {
      const evByte = resolveEnum(CALLBACK_EVENT_MAP, event, "callback event");
      if (typeof fnOrId === "function") {
        return this._withBinding({ kind: "callback", event: evByte, fn: fnOrId });
      }
      return this._with({ op: "BindCallback", event: evByte, id: fnOrId });
    }
    onClick(fnOrId) {
      return this.on("Click", fnOrId);
    }
    drag(spec) {
      const s = spec || {};
      const axis = resolveEnum(GESTURE_AXIS_MAP, s.axis == null ? "Free" : s.axis, "gesture axis");
      const thresholdDp = s.thresholdDp == null ? 0 : s.thresholdDp;
      const command = s.command == null ? null : s.command;
      if (typeof s.callback === "function") {
        return this._withBinding({
          kind: "drag",
          axis: axis,
          thresholdDp: thresholdDp,
          command: command,
          fn: s.callback,
        });
      }
      return this._with({
        op: "Drag",
        axis: axis,
        thresholdDp: thresholdDp,
        command: command,
        callback: s.callback == null ? null : s.callback,
      });
    }
    gesture(spec) {
      const s = spec || {};
      if (typeof s.callback === "function") {
        return this._withBinding({ kind: "gesture", spec: s, fn: s.callback });
      }
      return this._with(normalizeGestureOp(s, s.callback == null ? 0 : s.callback));
    }
    shortcut(spec) {
      const s = spec || {};
      const next = this._with({
        op: "Shortcut",
        primary: Boolean(s.primary),
        shift: Boolean(s.shift),
        alt: Boolean(s.alt),
        key: resolveEnum(KEY_MAP, s.key, "key"),
        command: s.command,
      });
      return typeof s.handler === "function"
        ? next._withBinding({ kind: "shortcut", id: s.command, fn: s.handler })
        : next;
    }
    actionIntent(intent) {
      return this._with({ op: "ActionIntent", value: resolveEnum(INTENT_MAP, intent, "intent") });
    }
    agentAction(name, description, risk) {
      return this._with({
        op: "AgentAction",
        name: String(name),
        description: description == null ? "" : String(description),
        risk: resolveEnum(RISK_MAP, risk == null ? "ReadOnly" : risk, "risk tier"),
      });
    }
    cursor(kind) {
      return this._with({ op: "Cursor", value: resolveEnum(CURSOR_MAP, kind, "cursor") });
    }
    hitSlop(v) {
      return this._with({ op: "HitSlop", value: normalizeInsets(v) });
    }

    // --- 5. 动效过渡 ---
    transition(spec) {
      return this._with(normalizeTransitionOp(spec));
    }

    // --- 6. 无障碍与焦点 ---
    axRole(role) {
      return this._with({ op: "AxRole", value: resolveEnum(ROLE_MAP, role, "accessible role") });
    }
    axName(name) {
      return this._with({ op: "AxName", value: String(name) });
    }
    axStates(setBits, clearBits) {
      return this._with({
        op: "AxStates",
        set: validateAxStates(setBits == null ? 0 : setBits),
        clear: validateAxStates(clearBits == null ? 0 : clearBits),
      });
    }
    axLive(mode) {
      return this._with({ op: "AxLive", value: resolveEnum(LIVE_REGION_MAP, mode, "live region") });
    }
    focusOrder(order) {
      return this._with({ op: "FocusOrder", value: order });
    }
    focusable(val) {
      return this._with({ op: "Focusable", value: Boolean(val) });
    }
    focusTrap(val) {
      return this._with({ op: "FocusTrap", value: Boolean(val) });
    }

    // --- 7. 环境覆盖 ---
    envOverride(ov) {
      return this._with({ op: "EnvOverride", value: normalizeEnvOverride(ov) });
    }

    // --- 8. 自定义绘制 ---
    customPaint(itemsOrCallback) {
      return this._with(normalizeCustomPaintOp(itemsOrCallback));
    }
  }

  // -------------------------------------------------------------------------
  // 宿主环境辅助(Web / Node 无 globalThis.forma 时安全加载,可经 attachWebHost 挂载)
  // -------------------------------------------------------------------------
  function hasHost() {
    return typeof global.forma !== "undefined" && global.forma !== null;
  }

  function hostLastError(fallback) {
    if (hasHost() && typeof global.forma.lastError === "function") {
      return global.forma.lastError() || fallback;
    }
    return fallback;
  }

  function checkWriteGuard() {
    if (hasHost() && typeof global.forma.checkWriteGuard === "function") {
      if (global.forma.checkWriteGuard() < 0) {
        const err = new Error(hostLastError("GuardViolation"));
        err.code = "GuardViolation";
        throw err;
      }
    }
  }

  // -------------------------------------------------------------------------
  // FUIC v2 批次提交辅助
  // -------------------------------------------------------------------------
  function flushBatch(batch) {
    if (batch.count === 0) return;
    if (!hasHost() || typeof global.forma.submitBatch !== "function") {
      throw new Error("Forma host is not attached; call FormaTS.attachWebHost(wasmHost) first");
    }
    const buf = batch.finish();
    if (global.forma.submitBatch(buf) < 0) {
      const msg = hostLastError("submitBatch failed");
      const err = new Error(msg);
      err.__formaHostError = true;
      throw err;
    }
  }

  // -------------------------------------------------------------------------
  // 纯 JS Push-Pull 响应式 DAG(QuickJS / Node / Web 同构)
  // + 宿主写守卫(`forma.checkWriteGuard`)与命名信号快照(`snapshotSignals`/`restoreSignals`)
  // -------------------------------------------------------------------------
  const MAX_REACTIVE_DEPTH = 64;
  const RX_SIGNAL = 0;
  const RX_MEMO = 1;
  const RX_EFFECT = 2;
  const RX_CLEAN = 0;
  const RX_CHECK = 1;
  const RX_DIRTY = 2;
  const RX_TAG_NAME = ["signal", "memo", "effect"];

  const rxOwners = new Map();
  const rxNodes = new Map();
  const rxMeta = new Map();
  const rxEvalStack = [];
  const rxFlushUndo = new Map();
  const rxFlushParticipants = new Set();
  const rxDirtyQueue = [];
  const rxDirtySet = new Set();
  let rxNextOwnerId = 1;
  let rxNextNodeId = 1;
  let rxNextSeq = 0;
  let rxNextVer = 1;
  let currentOwner = 0;
  let flushActive = false;
  let flushRound = 0;
  let lastFlushVisited = 0;

  function enqueueDirtyEffect(node) {
    if (!node || node.disposed || node.tag !== RX_EFFECT || node.state === RX_CLEAN) return;
    if (rxDirtySet.has(node.id)) return;
    rxDirtySet.add(node.id);
    rxDirtyQueue.push(node);
  }

  function pruneDirtyQueue(extra) {
    const survivors = [];
    rxDirtySet.clear();
    for (let i = 0; i < rxDirtyQueue.length; i += 1) {
      const n = rxDirtyQueue[i];
      if (n && !n.disposed && n.tag === RX_EFFECT && n.state !== RX_CLEAN && !rxDirtySet.has(n.id)) {
        rxDirtySet.add(n.id);
        survivors.push(n);
      }
    }
    if (extra) {
      for (let i = 0; i < extra.length; i += 1) {
        const n = extra[i];
        if (n && !n.disposed && n.tag === RX_EFFECT && n.state !== RX_CLEAN && !rxDirtySet.has(n.id)) {
          rxDirtySet.add(n.id);
          survivors.push(n);
        }
      }
    }
    rxDirtyQueue.length = 0;
    for (let i = 0; i < survivors.length; i += 1) {
      rxDirtyQueue.push(survivors[i]);
    }
  }

  rxOwners.set(0, { depth: 0, children: [], nodes: [] });

  function formatRxNode(id) {
    const node = rxNodes.get(id);
    const meta = rxMeta.get(id);
    const tag = node ? RX_TAG_NAME[node.tag] : "node";
    return meta ? tag + "(" + meta.key + ")#" + id : tag + "#" + id;
  }

  function cycleError(chain) {
    const msg = "ReactiveCycleDetected: " + chain.map(formatRxNode).join(" -> ");
    const err = new Error(msg);
    err.code = "ReactiveCycleDetected";
    return err;
  }

  function detectTypeTag(value) {
    if (value === null) return "null";
    if (Array.isArray(value)) return "array";
    const t = typeof value;
    if (t === "boolean" || t === "number" || t === "string" || t === "object") return t;
    return null;
  }

  function warnSnapshot(msg) {
    if (global.console && typeof global.console.warn === "function") {
      global.console.warn(msg);
    }
  }

  function allocNode(ownerId, tag, state, ready) {
    const owner = rxOwners.get(ownerId);
    if (!owner) throw new Error("Disposed");
    const id = rxNextNodeId++;
    const node = {
      id: id,
      tag: tag,
      ownerDepth: owner.depth,
      seq: rxNextSeq++,
      version: tag === RX_SIGNAL ? rxNextVer++ : 0,
      state: state,
      ready: ready,
      running: false,
      disposed: false,
      hasValue: false,
      value: undefined,
      fn: null,
      cleanup: null,
      deps: [],
      subs: [],
    };
    rxNodes.set(id, node);
    owner.nodes.push(id);
    return node;
  }

  function runCleanup(node) {
    const fn = node.cleanup;
    if (typeof fn !== "function") return;
    node.cleanup = null;
    fn();
  }

  function disposeOwnerTree(ownerId) {
    const owner = rxOwners.get(ownerId);
    if (!owner) return;
    rxOwners.delete(ownerId);
    for (let i = 0; i < owner.children.length; i += 1) {
      disposeOwnerTree(owner.children[i]);
    }
    for (let i = 0; i < owner.nodes.length; i += 1) {
      const id = owner.nodes[i];
      const node = rxNodes.get(id);
      if (node) {
        node.disposed = true;
        try {
          runCleanup(node);
        } catch (err) {
          warnSnapshot("effect cleanup error during dispose: " + String((err && err.message) || err));
        }
        for (let d = 0; d < node.deps.length; d += 1) {
          const dep = rxNodes.get(node.deps[d].id);
          if (dep) dep.subs = dep.subs.filter(function (s) { return s !== id; });
        }
        for (let s = 0; s < node.subs.length; s += 1) {
          const sub = rxNodes.get(node.subs[s]);
          if (sub) sub.deps = sub.deps.filter(function (d) { return d.id !== id; });
        }
        rxNodes.delete(id);
      }
      rxMeta.delete(id);
    }
  }

  function createRoot(fn) {
    const parent = rxOwners.get(currentOwner);
    if (!parent) throw new Error("Disposed");
    const ownerId = rxNextOwnerId++;
    rxOwners.set(ownerId, { depth: parent.depth + 1, children: [], nodes: [] });
    parent.children.push(ownerId);
    const dispose = function () { disposeOwnerTree(ownerId); };
    const prev = currentOwner;
    currentOwner = ownerId;
    try {
      return fn(dispose);
    } finally {
      currentOwner = prev;
    }
  }

  function recordDep(dep) {
    if (rxEvalStack.length === 0) return;
    const obsId = rxEvalStack[rxEvalStack.length - 1];
    if (obsId === dep.id) throw cycleError([obsId, dep.id]);
    const obs = rxNodes.get(obsId);
    if (!obs || obs.disposed) return;
    let found = false;
    for (let i = 0; i < obs.deps.length; i += 1) {
      if (obs.deps[i].id === dep.id) {
        obs.deps[i].version = dep.version;
        found = true;
        break;
      }
    }
    if (!found) obs.deps.push({ id: dep.id, version: dep.version });
    if (dep.subs.indexOf(obsId) === -1) dep.subs.push(obsId);
  }

  function clearDeps(node) {
    const oldDeps = node.deps;
    node.deps = [];
    for (let i = 0; i < oldDeps.length; i += 1) {
      const dep = rxNodes.get(oldDeps[i].id);
      if (dep) dep.subs = dep.subs.filter(function (s) { return s !== node.id; });
    }
  }

  function anyDepChanged(node) {
    if (!node.ready) return true;
    for (let i = 0; i < node.deps.length; i += 1) {
      const d = node.deps[i];
      const dep = rxNodes.get(d.id);
      if (!dep || dep.version !== d.version) return true;
    }
    return false;
  }

  function markDownstream(seeds) {
    const stack = [];
    const seen = new Set();
    for (let i = 0; i < seeds.length; i += 1) {
      stack.push({ id: seeds[i], direct: true });
    }
    while (stack.length > 0) {
      const entry = stack.pop();
      const node = rxNodes.get(entry.id);
      if (!node || node.disposed) continue;
      if (node.tag === RX_EFFECT) {
        if (entry.direct) {
          node.state = RX_DIRTY;
          if (flushActive) rxFlushParticipants.add(node.id);
          enqueueDirtyEffect(node);
        } else if (node.state === RX_CLEAN) {
          node.state = RX_CHECK;
          if (flushActive) rxFlushParticipants.add(node.id);
          enqueueDirtyEffect(node);
        }
      } else if (node.tag === RX_MEMO) {
        if (node.state === RX_CLEAN) node.state = RX_CHECK;
        if (!seen.has(node.id)) {
          seen.add(node.id);
          for (let j = 0; j < node.subs.length; j += 1) {
            stack.push({ id: node.subs[j], direct: false });
          }
        }
      }
    }
  }

  function checkCycle(id, node) {
    const idx = rxEvalStack.indexOf(id);
    if (idx !== -1) {
      const chain = rxEvalStack.slice(idx).concat([id]);
      const err = cycleError(chain);
      err.__rxCycleIds = chain;
      throw err;
    }
    if (node.running) {
      const chain = [id, id];
      const err = cycleError(chain);
      err.__rxCycleIds = chain;
      throw err;
    }
    if (rxEvalStack.length >= MAX_REACTIVE_DEPTH) {
      const chain = rxEvalStack.concat([id]);
      const err = cycleError(chain);
      err.__rxCycleIds = chain;
      throw err;
    }
  }

  function runEval(node) {
    checkCycle(node.id, node);
    clearDeps(node);
    node.running = true;
    // Reset to Clean before running so indirect Memo->Effect writes during execution stay Check/Dirty.
    node.state = RX_CLEAN;
    let ok = false;
    let changed = false;
    let pushed = false;
    try {
      if (node.tag === RX_EFFECT) {
        runCleanup(node);
      }
      rxEvalStack.push(node.id);
      pushed = true;
      const next = node.fn();
      if (node.tag === RX_MEMO) {
        changed = !node.hasValue || !Object.is(node.value, next);
        node.value = next;
        node.hasValue = true;
      } else if (node.tag === RX_EFFECT) {
        node.cleanup = typeof next === "function" ? next : null;
      }
      ok = true;
    } finally {
      if (pushed) rxEvalStack.pop();
      node.running = false;
      if (ok) {
        node.ready = true;
        if (changed) node.version = rxNextVer++;
        if (node.tag === RX_MEMO && changed) {
          for (let i = 0; i < node.subs.length; i += 1) {
            const sub = rxNodes.get(node.subs[i]);
            if (sub && sub.state === RX_CLEAN) {
              sub.state = RX_CHECK;
              if (sub.tag === RX_EFFECT) {
                if (flushActive) rxFlushParticipants.add(sub.id);
                enqueueDirtyEffect(sub);
              }
            }
          }
        }
      } else if (node.tag === RX_MEMO) {
        node.ready = false;
        node.state = RX_DIRTY;
      } else {
        // Unqueue throwing effects so subsequent unrelated signal writes are not poisoned.
        node.ready = true;
        node.state = RX_CLEAN;
      }
    }
  }

  function stabilizeNode(node, isMemo) {
    for (let guard = 0; guard < MAX_REACTIVE_DEPTH; guard += 1) {
      if (node.disposed) throw new Error("Disposed");
      checkCycle(node.id, node);
      if (!node.ready || node.state === RX_DIRTY) {
        runEval(node);
        return isMemo ? node.value : undefined;
      }
      if (node.state === RX_CLEAN) {
        return isMemo ? node.value : undefined;
      }
      const pendingMemos = [];
      for (let i = 0; i < node.deps.length; i += 1) {
        const dep = rxNodes.get(node.deps[i].id);
        if (dep && dep.tag === RX_MEMO && dep.state !== RX_CLEAN) {
          pendingMemos.push(dep);
        }
      }
      if (pendingMemos.length > 0) {
        for (let i = 0; i < pendingMemos.length; i += 1) {
          stabilizeNode(pendingMemos[i], true);
        }
        continue;
      }
      if (anyDepChanged(node)) {
        runEval(node);
        return isMemo ? node.value : undefined;
      }
      node.state = RX_CLEAN;
      return isMemo ? node.value : undefined;
    }
    const chain = rxEvalStack.concat([node.id, node.id]);
    const err = cycleError(chain);
    err.__rxCycleIds = chain;
    throw err;
  }

  function depDepth(id, cache, visiting) {
    if (cache.has(id)) return cache.get(id);
    if (visiting.has(id)) return 0;
    visiting.add(id);
    const node = rxNodes.get(id);
    let maxD = 0;
    if (node) {
      for (let i = 0; i < node.deps.length; i += 1) {
        const d = depDepth(node.deps[i].id, cache, visiting) + 1;
        if (d > maxD) maxD = d;
      }
    }
    visiting.delete(id);
    cache.set(id, maxD);
    return maxD;
  }

  function rollbackFlush(cycleIds) {
    const stack = [];
    const seenMemos = new Set();
    rxFlushUndo.forEach(function (saved, sigId) {
      const sig = rxNodes.get(sigId);
      if (!sig) return;
      sig.value = saved.value;
      sig.version = saved.version;
      for (let i = 0; i < sig.subs.length; i += 1) {
        stack.push(sig.subs[i]);
      }
    });
    // Mark all transitive downstream Memos Dirty so stale values cached mid-cycle are never served.
    while (stack.length > 0) {
      const id = stack.pop();
      if (seenMemos.has(id)) continue;
      const node = rxNodes.get(id);
      if (!node || node.disposed) continue;
      if (node.tag === RX_MEMO) {
        seenMemos.add(id);
        node.state = RX_DIRTY;
        for (let i = 0; i < node.subs.length; i += 1) {
          stack.push(node.subs[i]);
        }
      }
    }
    const resetIds = new Set(cycleIds);
    rxFlushParticipants.forEach(function (id) {
      resetIds.add(id);
    });
    for (let i = 0; i < rxEvalStack.length; i += 1) {
      resetIds.add(rxEvalStack[i]);
    }
    // Reset only flush/cycle participants so unrelated pre-existing dirty effects stay queued.
    resetIds.forEach(function (id) {
      const node = rxNodes.get(id);
      if (!node) return;
      if (node.tag === RX_EFFECT) node.state = RX_CLEAN;
      node.running = false;
    });
    const chain = cycleIds.length > 0 ? cycleIds.concat([cycleIds[0]]) : [];
    return cycleError(chain);
  }

  function flushRx() {
    if (flushActive) return;
    flushActive = true;
    flushRound = 0;
    lastFlushVisited = 0;
    rxFlushUndo.clear();
    rxFlushParticipants.clear();
    let currentCandidates = null;
    try {
      while (rxDirtyQueue.length > 0) {
        const batch = rxDirtyQueue.splice(0, rxDirtyQueue.length);
        rxDirtySet.clear();
        const candidates = [];
        for (let i = 0; i < batch.length; i += 1) {
          const node = batch[i];
          lastFlushVisited += 1;
          if (!node.disposed && node.tag === RX_EFFECT && node.state !== RX_CLEAN) {
            candidates.push(node);
          }
        }
        if (candidates.length === 0) continue;
        currentCandidates = candidates;
        if (flushRound >= MAX_REACTIVE_DEPTH) {
          throw rollbackFlush(candidates.map(function (n) { return n.id; }));
        }
        flushRound += 1;
        if (candidates.length > 1) {
          const depthCache = new Map();
          const visiting = new Set();
          candidates.sort(function (a, b) {
            if (a.ownerDepth !== b.ownerDepth) return a.ownerDepth - b.ownerDepth;
            const da = depDepth(a.id, depthCache, visiting);
            const db = depDepth(b.id, depthCache, visiting);
            if (da !== db) return da - db;
            return a.seq - b.seq;
          });
        }
        for (let i = 0; i < candidates.length; i += 1) {
          stabilizeNode(candidates[i], false);
        }
        currentCandidates = null;
      }
    } catch (err) {
      if (err && err.code === "ReactiveCycleDetected") {
        rollbackFlush(err.__rxCycleIds || []);
      }
      pruneDirtyQueue(currentCandidates);
      throw err;
    } finally {
      rxFlushUndo.clear();
      rxFlushParticipants.clear();
      flushActive = false;
      flushRound = 0;
    }
  }

  function signal(initial, options) {
    const node = allocNode(currentOwner, RX_SIGNAL, RX_CLEAN, true);
    node.value = initial;
    node.hasValue = true;
    const read = function () {
      if (node.disposed) throw new Error("Disposed");
      recordDep(node);
      return node.value;
    };
    const write = function (next) {
      checkWriteGuard();
      if (node.disposed) throw new Error("Disposed");
      // Read raw node.value without calling read() so writing a signal never subscribes the observer.
      const prev = node.value;
      if (Object.is(prev, next)) return;
      // Top-level signal.set() commits before flushRx() (not undone on cycle), matching reactive.rs.
      if (flushActive && !rxFlushUndo.has(node.id)) {
        rxFlushUndo.set(node.id, { value: prev, version: node.version });
      }
      node.value = next;
      node.version = rxNextVer++;
      markDownstream(node.subs);
      flushRx();
    };
    const handle = {
      get value() { return read(); },
      set value(next) { write(next); },
      get: read,
      set: write,
    };
    if (typeof options === "string" && options.length > 0) {
      rxMeta.set(node.id, { scope_id: currentOwner, key: options, handle: handle });
    } else if (options && typeof options === "object") {
      const key = options.key != null ? options.key : options.name;
      if (key != null && String(key).length > 0) {
        const scope = options.scope_id != null
          ? options.scope_id
          : (options.scope != null ? options.scope : currentOwner);
        rxMeta.set(node.id, { scope_id: scope, key: String(key), handle: handle });
      }
    }
    return handle;
  }

  function snapshotSignals() {
    const entries = [];
    rxMeta.forEach(function (meta, id) {
      const node = rxNodes.get(id);
      if (!node || node.disposed) return;
      const val = node.value;
      const tag = detectTypeTag(val);
      if (tag === null) return;
      if (tag === "number" && !Number.isFinite(val)) return;
      let valueJson;
      try {
        valueJson = JSON.stringify(val);
      } catch (_err) {
        return;
      }
      if (typeof valueJson !== "string") return;
      entries.push({
        scope_id: meta.scope_id,
        key: meta.key,
        value_json: valueJson,
        type_tag: tag,
      });
    });
    return { schema_version: 1, entries: entries };
  }

  function restoreSignals(snapshot) {
    if (!snapshot || typeof snapshot !== "object" || snapshot.schema_version !== 1) {
      throw new Error("restoreSignals requires snapshot with schema_version: 1");
    }
    if (!Array.isArray(snapshot.entries)) {
      throw new Error("restoreSignals requires snapshot.entries array");
    }
    const index = new Map();
    rxMeta.forEach(function (meta, id) {
      const node = rxNodes.get(id);
      if (!node || node.disposed) return;
      const composite = String(meta.scope_id) + "\0" + meta.key;
      index.set(composite, { node: node, meta: meta });
    });
    let restored = 0;
    for (let i = 0; i < snapshot.entries.length; i += 1) {
      const entry = snapshot.entries[i];
      if (!entry || typeof entry !== "object") continue;
      const composite = String(entry.scope_id) + "\0" + String(entry.key);
      const target = index.get(composite);
      if (!target) continue;
      let parsed;
      try {
        parsed = JSON.parse(entry.value_json);
      } catch (_err) {
        warnSnapshot("restoreSignals: invalid JSON for '" + entry.key + "', skipping");
        continue;
      }
      const parsedTag = detectTypeTag(parsed);
      const currentTag = detectTypeTag(target.node.value);
      if (parsedTag !== entry.type_tag || (currentTag !== null && currentTag !== entry.type_tag)) {
        warnSnapshot(
          "restoreSignals: type_tag mismatch for '" + entry.key + "' (expected " +
            String(currentTag) + ", got " + String(entry.type_tag) + "), skipping"
        );
        continue;
      }
      target.meta.handle.set(parsed);
      restored += 1;
    }
    return restored;
  }

  function memo(fn) {
    const node = allocNode(currentOwner, RX_MEMO, RX_DIRTY, false);
    node.fn = fn;
    const read = function () {
      stabilizeNode(node, true);
      recordDep(node);
      return node.value;
    };
    return {
      get value() { return read(); },
      get: read,
    };
  }

  function effect(fn) {
    const node = allocNode(currentOwner, RX_EFFECT, RX_DIRTY, false);
    node.fn = fn;
    if (flushActive) {
      runEval(node);
    } else {
      enqueueDirtyEffect(node);
      flushRx();
    }
  }

  // -------------------------------------------------------------------------
  // FUEV v2 事件分发表(Callback / Command / KeyShortcut / Drag / OverlayClosed)
  // -------------------------------------------------------------------------
  let nextCallbackId = 1;
  const callbackHandlers = new Map();
  const nodeTriggerIds = new Map();
  const nodeModifierCallbackIds = new Map();
  const commandHandlers = new Map();
  const shortcutHandlers = new Map();
  const nodeCommandKeys = new Map();
  const nodeShortcutKeys = new Map();
  const dragHandlers = new Map();
  const modifierDragHandlers = new Map();
  const overlayCloseHandlers = new Map();

  function commandMapKey(id) {
    return typeof id === "bigint" ? id.toString() : String(id);
  }

  function registerScopedHandler(map, key, handle, fn) {
    let owners = map.get(key);
    if (!owners) {
      owners = new Map();
      map.set(key, owners);
    }
    owners.set(handle, fn);
  }

  function unregisterScopedHandler(map, key, handle) {
    const owners = map.get(key);
    if (!owners) return;
    owners.delete(handle);
    if (owners.size === 0) {
      map.delete(key);
    }
  }

  function latestScopedHandler(map, key) {
    const owners = map.get(key);
    if (!owners || owners.size === 0) return null;
    let last = null;
    owners.forEach(function (fn) { last = fn; });
    return last;
  }

  function createTx() {
    return { commits: [] };
  }

  function commitTx(tx) {
    for (let i = 0; i < tx.commits.length; i += 1) {
      tx.commits[i]();
    }
  }

  function bindOrUpdateTrigger(handle, fn, tx) {
    if (typeof fn !== "function") {
      const stale = nodeTriggerIds.get(handle);
      if (stale !== undefined) {
        tx.commits.push(function () {
          nodeTriggerIds.delete(handle);
          callbackHandlers.delete(stale);
        });
      }
      return null;
    }
    let cbId = nodeTriggerIds.get(handle);
    const isNew = cbId === undefined;
    if (isNew) {
      cbId = nextCallbackId++;
    }
    tx.commits.push(function () {
      if (isNew) nodeTriggerIds.set(handle, cbId);
      callbackHandlers.set(cbId, fn);
    });
    return cbId;
  }

  function clearNodeModifierBindings(handle) {
    const modCbs = nodeModifierCallbackIds.get(handle);
    if (modCbs) {
      for (let i = 0; i < modCbs.length; i += 1) {
        callbackHandlers.delete(modCbs[i]);
      }
      nodeModifierCallbackIds.delete(handle);
    }
    modifierDragHandlers.delete(handle);
    const cmdKeys = nodeCommandKeys.get(handle);
    if (cmdKeys) {
      for (let i = 0; i < cmdKeys.length; i += 1) {
        unregisterScopedHandler(commandHandlers, cmdKeys[i], handle);
      }
      nodeCommandKeys.delete(handle);
    }
    const scKeys = nodeShortcutKeys.get(handle);
    if (scKeys) {
      for (let i = 0; i < scKeys.length; i += 1) {
        unregisterScopedHandler(shortcutHandlers, scKeys[i], handle);
      }
      nodeShortcutKeys.delete(handle);
    }
  }

  function stageClearNodeModifierBindings(handle, tx) {
    tx.commits.push(function () {
      clearNodeModifierBindings(handle);
    });
  }

  function resolveModifierBindings(handle, modifier, outOps, tx) {
    if (!(modifier instanceof Modifier) || modifier._bindings.length === 0) return;
    const modCbs = [];
    const modDrags = [];
    const cmdKeys = [];
    const scKeys = [];
    const pendingCallbacks = [];
    const pendingCommands = [];
    const pendingShortcuts = [];
    for (let i = 0; i < modifier._bindings.length; i += 1) {
      const b = modifier._bindings[i];
      if (b.kind === "callback") {
        const cbId = nextCallbackId++;
        pendingCallbacks.push([cbId, b.fn]);
        modCbs.push(cbId);
        outOps.push({ op: "BindCallback", event: b.event, id: cbId });
      } else if (b.kind === "gesture") {
        const cbId = nextCallbackId++;
        pendingCallbacks.push([cbId, b.fn]);
        modCbs.push(cbId);
        outOps.push(normalizeGestureOp(b.spec, cbId));
      } else if (b.kind === "drag") {
        // Dispatch Modifier.drag callback solely via UiEvent::Drag so each drag fires once.
        modDrags.push(b.fn);
        outOps.push({
          op: "Drag",
          axis: b.axis,
          thresholdDp: b.thresholdDp,
          command: b.command,
          callback: null,
        });
      } else if (b.kind === "command") {
        const ck = commandMapKey(b.id);
        pendingCommands.push([ck, b.fn]);
        cmdKeys.push(ck);
      } else if (b.kind === "shortcut") {
        const sk = commandMapKey(b.id);
        pendingShortcuts.push([sk, b.fn]);
        scKeys.push(sk);
      }
    }
    tx.commits.push(function () {
      for (let i = 0; i < pendingCallbacks.length; i += 1) {
        callbackHandlers.set(pendingCallbacks[i][0], pendingCallbacks[i][1]);
      }
      for (let i = 0; i < pendingCommands.length; i += 1) {
        registerScopedHandler(commandHandlers, pendingCommands[i][0], handle, pendingCommands[i][1]);
      }
      for (let i = 0; i < pendingShortcuts.length; i += 1) {
        registerScopedHandler(shortcutHandlers, pendingShortcuts[i][0], handle, pendingShortcuts[i][1]);
      }
      if (modCbs.length > 0) nodeModifierCallbackIds.set(handle, modCbs);
      if (modDrags.length > 0) modifierDragHandlers.set(handle, modDrags);
      if (cmdKeys.length > 0) nodeCommandKeys.set(handle, cmdKeys);
      if (scKeys.length > 0) nodeShortcutKeys.set(handle, scKeys);
    });
  }

  function cleanupSubtreeHandlers(tree) {
    const h = tree.handle;
    const triggerId = nodeTriggerIds.get(h);
    if (triggerId !== undefined) {
      nodeTriggerIds.delete(h);
      callbackHandlers.delete(triggerId);
    }
    clearNodeModifierBindings(h);
    dragHandlers.delete(h);
    overlayCloseHandlers.delete(h);
    for (let i = 0; i < tree.children.length; i += 1) {
      cleanupSubtreeHandlers(tree.children[i]);
    }
  }

  function stageCleanupSubtreeHandlers(tree, tx) {
    const h = tree.handle;
    const triggerId = nodeTriggerIds.get(h);
    if (triggerId !== undefined) {
      tx.commits.push(function () {
        nodeTriggerIds.delete(h);
        callbackHandlers.delete(triggerId);
      });
    }
    stageClearNodeModifierBindings(h, tx);
    tx.commits.push(function () {
      dragHandlers.delete(h);
      overlayCloseHandlers.delete(h);
    });
    for (let i = 0; i < tree.children.length; i += 1) {
      stageCleanupSubtreeHandlers(tree.children[i], tx);
    }
  }

  function dispatchEvents() {
    if (!hasHost() || typeof global.forma.drainEvents !== "function") return 0;
    const buf = global.forma.drainEvents();
    if (!buf || buf.byteLength === 0) return 0;
    const events = IR.decodeEvents(buf);
    let invoked = 0;
    for (let i = 0; i < events.length; i += 1) {
      const ev = events[i];
      if (ev.tag === "Callback") {
        const fn = callbackHandlers.get(ev.callback);
        if (fn) {
          fn(ev);
          invoked += 1;
        }
      } else if (ev.tag === "Command") {
        const fn = latestScopedHandler(commandHandlers, commandMapKey(ev.command));
        if (fn) {
          fn(ev);
          invoked += 1;
        }
      } else if (ev.tag === "KeyShortcut") {
        const key = commandMapKey(ev.command);
        const fn = latestScopedHandler(shortcutHandlers, key) || latestScopedHandler(commandHandlers, key);
        if (fn) {
          fn(ev);
          invoked += 1;
        }
      } else if (ev.tag === "Drag") {
        const propFn = dragHandlers.get(ev.node);
        if (propFn) {
          propFn(ev);
          invoked += 1;
        }
        const modFns = modifierDragHandlers.get(ev.node);
        if (modFns) {
          for (let j = 0; j < modFns.length; j += 1) {
            modFns[j](ev);
            invoked += 1;
          }
        }
      } else if (ev.tag === "OverlayClosed") {
        const fn = overlayCloseHandlers.get(ev.node);
        if (fn) {
          fn(ev);
          invoked += 1;
        }
      }
    }
    return invoked;
  }

  if (hasHost()) {
    global.forma.dispatchEvents = dispatchEvents;
    global.forma.dispatchActions = dispatchEvents;
  }

  function attachWebHost(wasmHost) {
    if (!wasmHost || typeof wasmHost.submit_fuic !== "function") {
      throw new TypeError("attachWebHost requires a wasmHost exposing submit_fuic");
    }
    let lastErrorMessage = "";
    const host = {
      submitBatch: function (buf) {
        try {
          const bytes = buf instanceof Uint8Array
            ? buf
            : (ArrayBuffer.isView(buf)
                ? new Uint8Array(buf.buffer, buf.byteOffset, buf.byteLength)
                : new Uint8Array(buf));
          const rc = wasmHost.submit_fuic(bytes);
          lastErrorMessage = "";
          return typeof rc === "number" ? rc : 0;
        } catch (err) {
          lastErrorMessage = String((err && err.message) || err);
          return -1;
        }
      },
      drainEvents: function () {
        if (typeof wasmHost.drain_events !== "function") {
          return new ArrayBuffer(0);
        }
        try {
          const out = wasmHost.drain_events();
          lastErrorMessage = "";
          if (out instanceof ArrayBuffer) return out;
          if (ArrayBuffer.isView(out)) {
            return out.buffer.slice(out.byteOffset, out.byteOffset + out.byteLength);
          }
          return new ArrayBuffer(0);
        } catch (err) {
          lastErrorMessage = String((err && err.message) || err);
          return new ArrayBuffer(0);
        }
      },
      tick: function () {
        if (typeof wasmHost.tick_fuic_web_host !== "function") {
          return 0;
        }
        try {
          const rc = wasmHost.tick_fuic_web_host();
          lastErrorMessage = "";
          return typeof rc === "number" ? rc : 0;
        } catch (err) {
          lastErrorMessage = String((err && err.message) || err);
          return -1;
        }
      },
      lastError: function () {
        return lastErrorMessage;
      },
      requestApproval: function (name) {
        if (typeof wasmHost.request_approval === "function") {
          try {
            const rc = wasmHost.request_approval(String(name));
            if (typeof rc === "number" && Number.isInteger(rc) && rc >= 0) {
              lastErrorMessage = "";
              return rc;
            }
            if (typeof rc === "number" && Number.isInteger(rc) && rc < 0) {
              if (!lastErrorMessage) {
                lastErrorMessage = "HITL approval request failed with code " + String(rc);
              }
              return -1;
            }
            lastErrorMessage = "HITL approval host returned invalid request id: " + String(rc);
            return -1;
          } catch (err) {
            lastErrorMessage =
              String((err && err.message) || err) || "HITL approval request failed";
            return -1;
          }
        }
        lastErrorMessage = "HITL approval host unavailable for action '" + String(name) + "'";
        return -1;
      },
      pendingApprovals: function () {
        if (typeof wasmHost.pending_approvals === "function") {
          try {
            const count = wasmHost.pending_approvals();
            if (typeof count === "number" && Number.isInteger(count) && count >= 0) {
              lastErrorMessage = "";
              return count;
            }
            lastErrorMessage = "HITL pending_approvals returned invalid count: " + String(count);
            return 0;
          } catch (err) {
            lastErrorMessage =
              String((err && err.message) || err) || "HITL pending_approvals failed";
            return 0;
          }
        }
        return 0;
      },
      dispatchEvents: dispatchEvents,
      dispatchActions: dispatchEvents,
    };
    if (typeof wasmHost.check_write_guard === "function") {
      host.checkWriteGuard = function () {
        try {
          const rc = wasmHost.check_write_guard();
          lastErrorMessage = "";
          return typeof rc === "number" ? rc : 0;
        } catch (err) {
          lastErrorMessage = String((err && err.message) || err);
          return -1;
        }
      };
    }
    global.forma = host;
    return host;
  }

  // -------------------------------------------------------------------------
  // Agent Action(HITL 台账对接)
  // -------------------------------------------------------------------------
  const pending = new Map();

  function agentAction(spec) {
    if (!spec || !spec.name || typeof spec.run !== "function") {
      throw new Error("agentAction requires {name, run}");
    }
    const meta = {
      name: spec.name,
      description: spec.description || "",
      risk: spec.risk || "read_only",
    };

    function invokeFromUser(payload) {
      return spec.run(payload || {});
    }

    function invokeFromAgent(payload) {
      if (meta.risk !== "destructive" && meta.risk !== "Destructive") {
        return spec.run(payload || {});
      }
      const id = global.forma.requestApproval(meta.name);
      if (id < 0) throw new Error(global.forma.lastError());
      pending.set(id, { action: spec, payload: payload || {} });
      const err = new Error("approval_required:" + id);
      err.code = "approval_required";
      err.request = id;
      throw err;
    }

    function approve(id) {
      throw new Error(
        "HITL approval request " + id + " must be confirmed by the Rust host, not from JS"
      );
    }

    return { meta, invokeFromUser, invokeFromAgent, approve };
  }

  // -------------------------------------------------------------------------
  // 声明式组件树与 FUIC v2 批量挂载/补丁
  // -------------------------------------------------------------------------
  let nextNodeId = 1;

  function h(kind, props) {
    const rawChildren = Array.prototype.slice.call(arguments, 2);
    const p = props || {};
    const children = [];
    for (let i = 0; i < rawChildren.length; i += 1) {
      const child = rawChildren[i];
      if (Array.isArray(child)) {
        for (let j = 0; j < child.length; j += 1) {
          if (child[j] != null) children.push(child[j]);
        }
      } else if (child != null) {
        children.push(child);
      }
    }
    if (kind === "button" && p.label != null && children.length === 0) {
      children.push(
        h("text", {
          role: "body",
          text: String(p.label),
          color: p.color == null ? IR.COLOR_ROLE.OnAccent : p.color,
        })
      );
    }
    if ((kind === "checkbox" || kind === "radio") && children.length === 0) {
      const checked = Boolean(p.checked);
      const disabled = Boolean(p.disabled);
      const markerBg = disabled
        ? [200, 200, 200, 255]
        : (checked ? IR.COLOR_ROLE.Accent : IR.COLOR_ROLE.Surface);
      children.push(h("view", { width: 16, height: 16, background: markerBg }));
      children.push(
        h("text", {
          role: "body",
          text: String(p.name == null ? "" : p.name),
          color: disabled ? IR.COLOR_ROLE.TextMuted : IR.COLOR_ROLE.Text,
        })
      );
    }
    if (kind === "input" && children.length === 0) {
      children.push(
        h("text", {
          role: "body",
          text: String(p.value == null ? "" : p.value),
          color: IR.COLOR_ROLE.Text,
        })
      );
    }
    return { kind, props: p, children };
  }

  function mergeDefaultProps(defaults, props) {
    return Object.assign({}, defaults, props || {});
  }

  function column(props) {
    const kids = Array.prototype.slice.call(arguments, 1);
    return h.apply(null, ["view", mergeDefaultProps({ direction: "column" }, props)].concat(kids));
  }

  function row(props) {
    const kids = Array.prototype.slice.call(arguments, 1);
    return h.apply(null, ["view", mergeDefaultProps({ direction: "row" }, props)].concat(kids));
  }

  function normalizeGridTrack(track) {
    if (track && typeof track === "object" && typeof track.kind === "string") {
      return track;
    }
    if (typeof track === "number") {
      return { kind: "Px", value: track };
    }
    if (typeof track === "string") {
      const s = track.trim().toLowerCase();
      if (s === "auto") return { kind: "Auto" };
      if (s === "min-content" || s === "mincontent") return { kind: "MinContent" };
      if (s === "max-content" || s === "maxcontent") return { kind: "MaxContent" };
      if (s.endsWith("fr")) return { kind: "Fr", value: Number(s.slice(0, -2)) };
      if (s.endsWith("%")) return { kind: "Percent", value: Number(s.slice(0, -1)) / 100 };
      if (s.endsWith("px")) return { kind: "Px", value: Number(s.slice(0, -2)) };
    }
    throw new RangeError("invalid GridTrack specification: " + track);
  }

  function normalizeGridTracks(tracks) {
    if (!Array.isArray(tracks)) {
      throw new TypeError("grid tracks must be an array");
    }
    if (tracks.length > IR.MAX_GRID_TRACKS) {
      throw new RangeError(
        "grid track count " + tracks.length + " exceeds MAX_GRID_TRACKS (" + IR.MAX_GRID_TRACKS + ")"
      );
    }
    return tracks.map(normalizeGridTrack);
  }

  function grid(props) {
    const p = props || {};
    const baseMod = Modifier.new().grid({
      columns: p.columns || [],
      rows: p.rows || [],
      autoFlow: p.autoFlow == null ? "Row" : p.autoFlow,
    });
    const mergedMod = p.modifier ? baseMod.merge(p.modifier) : baseMod;
    const kids = Array.prototype.slice.call(arguments, 1);
    return h.apply(null, ["view", Object.assign({}, p, { modifier: mergedMod })].concat(kids));
  }

  function stack(props) {
    const kids = Array.prototype.slice.call(arguments, 1);
    return h.apply(null, ["view", mergeDefaultProps({ direction: "column" }, props)].concat(kids));
  }

  function scroll(props) {
    const p = props || {};
    const axis = p.scrollAxis == null ? "Vertical" : p.scrollAxis;
    const baseMod = Modifier.new().scroll(axis, p.scrollOffset == null ? null : p.scrollOffset);
    const mergedMod = p.modifier ? baseMod.merge(p.modifier) : baseMod;
    const kids = Array.prototype.slice.call(arguments, 1);
    return h.apply(null, ["view", Object.assign({}, p, { modifier: mergedMod })].concat(kids));
  }

  function text(contentOrProps, props) {
    if (contentOrProps && typeof contentOrProps === "object") {
      return h("text", contentOrProps);
    }
    return h("text", Object.assign({}, props || {}, { text: contentOrProps == null ? "" : String(contentOrProps) }));
  }

  function title(content, props) {
    return text(content, mergeDefaultProps({ role: "title" }, props));
  }

  function caption(content, props) {
    return text(content, mergeDefaultProps({ role: "caption" }, props));
  }

  function button(labelOrProps, propsOrOnTrigger) {
    if (labelOrProps && typeof labelOrProps === "object") {
      return h("button", labelOrProps);
    }
    const label = labelOrProps == null ? "" : String(labelOrProps);
    const extra = typeof propsOrOnTrigger === "function"
      ? { onTrigger: propsOrOnTrigger }
      : (propsOrOnTrigger || {});
    return h("button", Object.assign({}, extra, { label: label }));
  }

  function input(props) {
    return h("input", props || {});
  }

  function checkbox(props) {
    return h("checkbox", props || {});
  }

  function radio(props) {
    return h("radio", props || {});
  }

  function buttonLabelOf(vnode) {
    if (vnode.props && vnode.props.label != null) return String(vnode.props.label);
    if (vnode.children.length > 0 && vnode.children[0].kind === "text") {
      return vnode.children[0].props.text == null ? "" : String(vnode.children[0].props.text);
    }
    return "";
  }

  function resolveTextRole(role) {
    if (role == null) return IR.TEXT_ROLE.Body;
    return resolveEnum(TEXT_ROLE_MAP, role, "text role");
  }

  function buildAxStateBits(p) {
    let setBits = 0;
    let clearBits = 0;
    if (p.axStates != null) {
      setBits = validateAxStates(p.axStates);
      clearBits = IR.ALL_AX_STATES_MASK & ~setBits;
    }
    const flags = [
      ["disabled", IR.AX_STATE.DISABLED],
      ["checked", IR.AX_STATE.CHECKED],
      ["selected", IR.AX_STATE.SELECTED],
      ["multiselectable", IR.AX_STATE.MULTISELECTABLE],
    ];
    for (let i = 0; i < flags.length; i += 1) {
      const key = flags[i][0];
      const bit = flags[i][1];
      if (p[key] !== undefined && p[key] !== null) {
        if (p[key]) {
          setBits |= bit;
          clearBits &= ~bit;
        } else {
          clearBits |= bit;
          setBits &= ~bit;
        }
      }
    }
    return { set: setBits, clear: clearBits };
  }

  function buildCreateModifiers(handle, vnode, tx) {
    const p = vnode.props || {};
    const ops = [];

    if (vnode.kind === "view" || vnode.kind === "overlay") {
      ops.push({
        op: "Direction",
        value: resolveEnum(DIRECTION_MAP, p.direction === "row" ? "Row" : "Column", "direction"),
      });
      if (p.padding != null) ops.push({ op: "Padding", value: normalizeInsets(p.padding) });
      if (p.margin != null) ops.push({ op: "Margin", value: normalizeInsets(p.margin) });
      if (p.gap != null) ops.push({ op: "Gap", value: p.gap });
      if (p.width != null) ops.push({ op: "Width", value: toSizeSpec(p.width) });
      if (p.height != null) ops.push({ op: "Height", value: toSizeSpec(p.height) });
      if (p.minHeight != null) {
        ops.push({ op: "MinSize", width: { kind: "Auto" }, height: toSizeSpec(p.minHeight) });
      }
      if (p.align != null || p.justify != null) {
        ops.push({
          op: "Align",
          items: p.align == null ? null : resolveEnum(ALIGN_MAP, p.align, "align"),
          justify: p.justify == null ? null : resolveEnum(JUSTIFY_MAP, p.justify, "justify"),
          alignSelf: null,
        });
      }
      if (p.overflow === "hidden") ops.push({ op: "Clip", value: IR.CLIP_SHAPE.Rect });
      if (p.flexShrink != null || p.shrink === false || p.flexGrow != null) {
        ops.push({
          op: "Flex",
          grow: p.flexGrow == null ? null : p.flexGrow,
          shrink: p.flexShrink != null ? p.flexShrink : (p.shrink === false ? 0 : null),
          basis: null,
          wrap: null,
        });
      }
      if (p.scrollOffset != null) {
        ops.push({
          op: "Scroll",
          axis: resolveEnum(SCROLL_AXIS_MAP, p.scrollAxis == null ? "Vertical" : p.scrollAxis, "scroll axis"),
          offset: p.scrollOffset,
        });
      }
      if (p.role != null) {
        ops.push({ op: "AxRole", value: resolveEnum(ROLE_MAP, p.role, "accessible role") });
        ops.push({ op: "AxName", value: p.name == null ? "" : String(p.name) });
      } else if (p.name != null && String(p.name).length > 0) {
        ops.push({ op: "AxRole", value: IR.ROLE.Generic });
        ops.push({ op: "AxName", value: String(p.name) });
      }
    } else if (vnode.kind === "text") {
      if (p.width != null) ops.push({ op: "Width", value: toSizeSpec(p.width) });
      if (p.height != null) ops.push({ op: "Height", value: toSizeSpec(p.height) });
      if (p.padding != null) ops.push({ op: "Padding", value: normalizeInsets(p.padding) });
      if (p.margin != null) ops.push({ op: "Margin", value: normalizeInsets(p.margin) });
      // 与 forma-rust-dsl/src/mount.rs:1438-1439 对齐:Text 节点始终注册 Role::Text + content。
      ops.push({ op: "AxRole", value: IR.ROLE.Text });
      ops.push({ op: "AxName", value: p.text == null ? "" : String(p.text) });
    } else if (vnode.kind === "button") {
      ops.push({
        op: "Align",
        items: IR.LAYOUT_ALIGN.Center,
        justify: IR.LAYOUT_JUSTIFY.Center,
        alignSelf: null,
      });
      ops.push({ op: "Width", value: toSizeSpec(p.width != null ? p.width : 120) });
      ops.push({ op: "Height", value: toSizeSpec(p.height != null ? p.height : 40) });
      if (p.padding != null) ops.push({ op: "Padding", value: normalizeInsets(p.padding) });
      if (p.margin != null) ops.push({ op: "Margin", value: normalizeInsets(p.margin) });
      const label = p.name != null && String(p.name).length > 0
        ? String(p.name)
        : (buttonLabelOf(vnode) || "button");
      ops.push({ op: "AxRole", value: IR.ROLE.Button });
      ops.push({ op: "AxName", value: label });
    } else if (vnode.kind === "input") {
      const label = String(p.name != null ? p.name : (p.value != null ? p.value : ""));
      if (!label) throw new Error("form control requires non-empty value/name");
      ops.push({ op: "Align", items: IR.LAYOUT_ALIGN.Center, justify: null, alignSelf: null });
      ops.push({ op: "Gap", value: p.gap != null ? p.gap : 6 });
      ops.push({ op: "Padding", value: normalizeInsets(p.padding != null ? p.padding : 8) });
      ops.push({ op: "Width", value: toSizeSpec(p.width != null ? p.width : 200) });
      ops.push({ op: "Height", value: toSizeSpec(p.height != null ? p.height : 32) });
      ops.push({ op: "AxRole", value: IR.ROLE.TextInput });
      ops.push({ op: "AxName", value: label });
    } else if (vnode.kind === "checkbox" || vnode.kind === "radio") {
      const label = String(p.name != null ? p.name : "");
      if (!label) throw new Error("form control requires non-empty value/name");
      ops.push({ op: "Align", items: IR.LAYOUT_ALIGN.Center, justify: null, alignSelf: null });
      ops.push({ op: "Gap", value: p.gap != null ? p.gap : 8 });
      ops.push({ op: "Height", value: toSizeSpec(p.height != null ? p.height : 24) });
      if (p.width != null) ops.push({ op: "Width", value: toSizeSpec(p.width) });
      ops.push({
        op: "AxRole",
        value: vnode.kind === "checkbox" ? IR.ROLE.Checkbox : IR.ROLE.Radio,
      });
      ops.push({ op: "AxName", value: label });
    }

    if (p.background !== undefined && p.background !== null) {
      ops.push({ op: "Background", value: toColorSpec(p.background) });
    }
    if (p.color !== undefined && p.color !== null && vnode.kind === "text") {
      ops.push({ op: "Foreground", value: toColorSpec(p.color) });
    }
    if (p.surface !== undefined && p.surface !== null) {
      ops.push({ op: "Surface", value: resolveEnum(SURFACE_MAP, p.surface, "surface") });
    }
    if (p.border != null) {
      ops.push({
        op: "Border",
        width: p.border.width,
        color: toColorSpec(p.border.color),
      });
    }
    if (p.cornerRadius != null) {
      ops.push({
        op: "CornerRadius",
        kind: "Explicit",
        radii: normalizeRadii(p.cornerRadius),
      });
    }
    if (p.shadow != null) {
      ops.push({
        op: "Shadow",
        color: p.shadow.color || [0, 0, 0, 64],
        blur: p.shadow.blur == null ? 0 : p.shadow.blur,
        spread: p.shadow.spread == null ? 0 : p.shadow.spread,
        offset: p.shadow.offset || [0, 0],
      });
    }
    if (p.opacity != null) {
      ops.push({ op: "Opacity", value: p.opacity });
    }
    if (p.clip !== undefined) {
      ops.push({ op: "Clip", value: resolveClip(p.clip) });
    }
    if (p.intent != null) {
      ops.push({ op: "ActionIntent", value: resolveEnum(INTENT_MAP, p.intent, "intent") });
    }

    const axStateBits = buildAxStateBits(p);
    if (axStateBits.set !== 0 || axStateBits.clear !== 0) {
      ops.push({ op: "AxStates", set: axStateBits.set, clear: axStateBits.clear });
    }

    // 事务暂存:仅在 flushBatch 成功后才提交到全局 handler map 与 tree,防止 Rust 拒绝后 JS 状态分叉。
    stageClearNodeModifierBindings(handle, tx);
    if (p.modifier instanceof Modifier) {
      const modOps = p.modifier._ops;
      for (let i = 0; i < modOps.length; i += 1) {
        ops.push(modOps[i]);
      }
      resolveModifierBindings(handle, p.modifier, ops, tx);
    }

    const triggerId = bindOrUpdateTrigger(handle, p.onTrigger, tx);
    if (triggerId !== null) {
      ops.push({ op: "BindCallback", event: IR.CALLBACK_EVENT.Click, id: triggerId });
    }

    if (typeof p.onDrag === "function") {
      const hasDragOp = ops.some(function (op) {
        return op && (op.op === "Drag" || (op.op === "Gesture" && op.kind === "Drag"));
      });
      if (!hasDragOp) {
        ops.push({
          op: "Drag",
          axis: resolveEnum(GESTURE_AXIS_MAP, "Free", "gesture axis"),
          thresholdDp: 0,
          command: null,
          callback: null,
        });
      }
      tx.commits.push(function () { dragHandlers.set(handle, p.onDrag); });
    } else {
      tx.commits.push(function () { dragHandlers.delete(handle); });
    }
    if (typeof p.onOverlayClose === "function") {
      tx.commits.push(function () { overlayCloseHandlers.set(handle, p.onOverlayClose); });
    } else {
      tx.commits.push(function () { overlayCloseHandlers.delete(handle); });
    }

    return ops;
  }

  function emitCreateSubtree(batch, vnode, tx) {
    const handle = nextNodeId++;
    const p = vnode.props || {};
    const key = p.key != null ? String(p.key) : null;
    const kindByte = resolveEnum(NODE_KIND_MAP, vnode.kind, "node kind");
    batch.createNode(handle, kindByte, key);
    batch.setModifiers(handle, IR.MODIFIER_MODE.Replace, buildCreateModifiers(handle, vnode, tx));
    if (vnode.kind === "text") {
      batch.setText(
        handle,
        p.text == null ? "" : String(p.text),
        resolveTextRole(p.textRole != null ? p.textRole : p.role),
        Boolean(p.multiline)
      );
    }
    if (vnode.kind === "overlay") {
      batch.overlayOpen(
        handle,
        resolveEnum(OVERLAY_KIND_MAP, p.overlayKind == null ? "Modal" : p.overlayKind, "overlay kind"),
        p.anchor == null ? null : p.anchor,
        p.dismissOnOutside !== false,
        p.modalScrim !== false
      );
    }
    const children = [];
    for (let i = 0; i < vnode.children.length; i += 1) {
      const child = emitCreateSubtree(batch, vnode.children[i], tx);
      batch.insertChild(handle, child.handle, null);
      children.push(child);
    }
    return { vnode, handle, children };
  }

  function emitRemoveSubtree(batch, tree, tx) {
    stageCleanupSubtreeHandlers(tree, tx);
    if (tree.vnode.kind === "overlay") {
      batch.overlayClose(tree.handle);
    }
    batch.removeSubtree(tree.handle);
  }

  function childKey(vnode) {
    const props = vnode.props || {};
    return props.key == null ? null : String(props.key);
  }

  // 使用 Set/Map 杜绝 "toString" / "constructor" 等原型链碰撞。
  function allKeyedUnique(nodes) {
    if (!nodes.length) return false;
    const seen = new Set();
    for (let i = 0; i < nodes.length; i += 1) {
      const key = childKey(nodes[i]);
      if (key === null || seen.has(key)) return false;
      seen.add(key);
    }
    return true;
  }

  function emitPatchChildrenByIndex(batch, parentHandle, oldKids, newKids, tx) {
    const next = [];
    const common = Math.min(oldKids.length, newKids.length);
    for (let i = 0; i < common; i += 1) {
      if (oldKids[i].vnode.kind === newKids[i].kind) {
        next.push(emitPatchNode(batch, oldKids[i], newKids[i], tx));
      } else {
        emitRemoveSubtree(batch, oldKids[i], tx);
        const child = emitCreateSubtree(batch, newKids[i], tx);
        batch.insertChild(parentHandle, child.handle, i);
        next.push(child);
      }
    }
    for (let j = common; j < oldKids.length; j += 1) {
      emitRemoveSubtree(batch, oldKids[j], tx);
    }
    for (let k = oldKids.length; k < newKids.length; k += 1) {
      const child = emitCreateSubtree(batch, newKids[k], tx);
      batch.insertChild(parentHandle, child.handle, k);
      next.push(child);
    }
    return next;
  }

  function emitPatchChildrenKeyed(batch, parentHandle, oldKids, newKids, tx) {
    const byKey = new Map();
    for (let a = 0; a < oldKids.length; a += 1) {
      byKey.set(childKey(oldKids[a].vnode), oldKids[a]);
    }
    const next = [];
    const kept = new Set();
    for (let b = 0; b < newKids.length; b += 1) {
      const key = childKey(newKids[b]);
      const tree = byKey.get(key);
      if (tree) {
        byKey.delete(key);
        if (tree.vnode.kind === newKids[b].kind) {
          kept.add(tree.handle);
          next.push(emitPatchNode(batch, tree, newKids[b], tx));
        } else {
          emitRemoveSubtree(batch, tree, tx);
          const created = emitCreateSubtree(batch, newKids[b], tx);
          batch.insertChild(parentHandle, created.handle, null);
          next.push(created);
        }
      } else {
        const created = emitCreateSubtree(batch, newKids[b], tx);
        batch.insertChild(parentHandle, created.handle, null);
        next.push(created);
      }
    }
    for (let c = 0; c < oldKids.length; c += 1) {
      if (!kept.has(oldKids[c].handle)) {
        emitRemoveSubtree(batch, oldKids[c], tx);
      }
    }
    const current = [];
    for (let d = 0; d < oldKids.length; d += 1) {
      if (kept.has(oldKids[d].handle)) current.push(oldKids[d].handle);
    }
    for (let e = 0; e < next.length; e += 1) {
      const handle = next[e].handle;
      const pos = current.indexOf(handle);
      if (pos === e) continue;
      batch.insertChild(parentHandle, handle, e);
      if (pos >= 0) current.splice(pos, 1);
      current.splice(e, 0, handle);
    }
    return next;
  }

  function emitPatchNode(batch, tree, vnode, tx) {
    if (tree.vnode.kind !== vnode.kind) {
      throw new Error("cannot change node kind at runtime");
    }
    const p = vnode.props || {};
    batch.setModifiers(tree.handle, IR.MODIFIER_MODE.Replace, buildCreateModifiers(tree.handle, vnode, tx));
    if (vnode.kind === "text") {
      batch.setText(
        tree.handle,
        p.text == null ? "" : String(p.text),
        resolveTextRole(p.textRole != null ? p.textRole : p.role),
        Boolean(p.multiline)
      );
    }
    const oldKids = tree.children;
    const newKids = vnode.children;
    const keyed =
      oldKids.length > 0 &&
      newKids.length > 0 &&
      allKeyedUnique(oldKids.map(function (kid) { return kid.vnode; })) &&
      allKeyedUnique(newKids);
    const nextChildren = keyed
      ? emitPatchChildrenKeyed(batch, tree.handle, oldKids, newKids, tx)
      : emitPatchChildrenByIndex(batch, tree.handle, oldKids, newKids, tx);
    tx.commits.push(function () {
      tree.children = nextChildren;
      tree.vnode = vnode;
    });
    return tree;
  }

  function mount(vnode, parent) {
    const tx = createTx();
    const batch = new IR.FuicBatch();
    const tree = emitCreateSubtree(batch, vnode, tx);
    if (parent != null && parent > 0) {
      batch.insertChild(parent, tree.handle, null);
    }
    batch.commit(tree.handle);
    flushBatch(batch);
    commitTx(tx);
    return {
      root: tree.handle,
      patch: function (next) {
        const patchTx = createTx();
        const patchBatch = new IR.FuicBatch();
        const updated = emitPatchNode(patchBatch, tree, next, patchTx);
        patchBatch.commit(updated.handle);
        flushBatch(patchBatch);
        commitTx(patchTx);
        return updated.handle;
      },
      unmount: function () {
        const rmTx = createTx();
        const rmBatch = new IR.FuicBatch();
        emitRemoveSubtree(rmBatch, tree, rmTx);
        flushBatch(rmBatch);
        commitTx(rmTx);
      },
    };
  }

  function defineView(def) {
    if (!def || typeof def.render !== "function") {
      throw new Error("defineView requires {render}");
    }
    const initial = typeof def.state === "function" ? def.state() : {};
    const signals = {};
    Object.keys(initial).forEach(function (key) {
      signals[key] = signal(initial[key], key);
    });
    const vm = {
      state: signals,
      set: function (key, value) {
        if (!signals[key]) throw new Error("unknown state key: " + key);
        signals[key].set(value);
      },
    };
    let tree = null;
    let mounted = false;
    let disposeView = null;
    const controller = {
      vm,
      state: signals,
      set: vm.set,
      mount: function (parent) {
        if (mounted && tree) return tree.handle;
        let rootHandle = -1;
        let localDispose = null;
        try {
          disposeView = createRoot(function (dispose) {
            localDispose = dispose;
            effect(function () {
              // 首帧与后续更新均在同一 effect 内单次执行 render(消除 defineView 双重渲染)。
              const nextVnode = def.render(vm);
              const tx = createTx();
              const batch = new IR.FuicBatch();
              if (!mounted) {
                const nextTree = emitCreateSubtree(batch, nextVnode, tx);
                if (parent != null && parent > 0) {
                  batch.insertChild(parent, nextTree.handle, null);
                }
                batch.commit(nextTree.handle);
                flushBatch(batch);
                commitTx(tx);
                tree = nextTree;
                mounted = true;
                rootHandle = tree.handle;
              } else {
                const nextTree = emitPatchNode(batch, tree, nextVnode, tx);
                batch.commit(nextTree.handle);
                flushBatch(batch);
                commitTx(tx);
                tree = nextTree;
              }
            });
            return dispose;
          });
          return rootHandle;
        } catch (_err) {
          const d = disposeView || localDispose;
          if (d) {
            d();
            disposeView = null;
          }
          if (tree) {
            cleanupSubtreeHandlers(tree);
            tree = null;
          }
          mounted = false;
          return -1;
        }
      },
      update: function () {
        if (!mounted || !tree) throw new Error("defineView.mount() first");
        const tx = createTx();
        const batch = new IR.FuicBatch();
        const nextTree = emitPatchNode(batch, tree, def.render(vm), tx);
        batch.commit(nextTree.handle);
        flushBatch(batch);
        commitTx(tx);
        tree = nextTree;
      },
      unmount: function () {
        if (disposeView) {
          disposeView();
          disposeView = null;
        }
        if (mounted && tree) {
          const tx = createTx();
          const batch = new IR.FuicBatch();
          emitRemoveSubtree(batch, tree, tx);
          flushBatch(batch);
          commitTx(tx);
          tree = null;
          mounted = false;
        }
      },
    };
    return controller;
  }

  // -------------------------------------------------------------------------
  // 瘦身 SPEC-V2-04 镜像(纯 Schema / VNode / Modifier,零重复引擎逻辑)
  // -------------------------------------------------------------------------
  function field(name, spec) {
    if (!name) throw new Error("field requires a non-empty name");
    const s = spec || {};
    return {
      name: String(name),
      kind: s.kind || "text",
      label: s.label == null ? String(name) : String(s.label),
      required: Boolean(s.required),
      defaultValue: s.defaultValue,
      placeholder: s.placeholder == null ? "" : String(s.placeholder),
      options: Array.isArray(s.options) ? s.options.slice() : [],
      rules: Array.isArray(s.rules) ? s.rules.slice() : [],
      style: s.style || null,
    };
  }

  function formSchema(idOrSpec, fields) {
    if (idOrSpec && typeof idOrSpec === "object") {
      return {
        id: String(idOrSpec.id || "form"),
        title: idOrSpec.title == null ? "" : String(idOrSpec.title),
        submitLabel: idOrSpec.submitLabel == null ? "Submit" : String(idOrSpec.submitLabel),
        intent: idOrSpec.intent == null ? "primary" : idOrSpec.intent,
        fields: Array.isArray(idOrSpec.fields) ? idOrSpec.fields.slice() : [],
      };
    }
    return {
      id: String(idOrSpec || "form"),
      title: "",
      submitLabel: "Submit",
      intent: "primary",
      fields: Array.isArray(fields) ? fields.slice() : [],
    };
  }

  function useForm(schema, initialValues) {
    const init = initialValues || {};
    const fields = (schema && Array.isArray(schema.fields)) ? schema.fields : [];
    const fieldSignals = {};
    const errorSignals = {};
    const touchedSignals = {};
    const submitting = signal(false, schema && schema.id ? schema.id + ".submitting" : undefined);

    for (let i = 0; i < fields.length; i += 1) {
      const f = fields[i];
      const hasInit = Object.prototype.hasOwnProperty.call(init, f.name);
      const val = hasInit
        ? init[f.name]
        : (f.defaultValue !== undefined ? f.defaultValue : (f.kind === "boolean" ? false : ""));
      const scope = schema && schema.id ? schema.id : undefined;
      fieldSignals[f.name] = signal(val, scope ? { scope_id: scope, key: f.name } : f.name);
      errorSignals[f.name] = signal(null);
      touchedSignals[f.name] = signal(false);
    }

    return {
      schema,
      fields,
      submitting,
      get: function (name) {
        if (!fieldSignals[name]) throw new Error("unknown form field: " + name);
        return fieldSignals[name].get();
      },
      set: function (name, value) {
        if (!fieldSignals[name]) throw new Error("unknown form field: " + name);
        fieldSignals[name].set(value);
      },
      touch: function (name) {
        if (!touchedSignals[name]) throw new Error("unknown form field: " + name);
        touchedSignals[name].set(true);
      },
      error: function (name) {
        return errorSignals[name] ? errorSignals[name].get() : null;
      },
      setError: function (name, message) {
        if (!errorSignals[name]) throw new Error("unknown form field: " + name);
        errorSignals[name].set(message == null ? null : String(message));
      },
      clearErrors: function () {
        Object.keys(errorSignals).forEach(function (k) {
          errorSignals[k].set(null);
        });
      },
      values: function () {
        const out = {};
        for (let i = 0; i < fields.length; i += 1) {
          const name = fields[i].name;
          out[name] = fieldSignals[name].get();
        }
        return out;
      },
      reset: function () {
        for (let i = 0; i < fields.length; i += 1) {
          const f = fields[i];
          const hasInit = Object.prototype.hasOwnProperty.call(init, f.name);
          const val = hasInit
            ? init[f.name]
            : (f.defaultValue !== undefined ? f.defaultValue : (f.kind === "boolean" ? false : ""));
          fieldSignals[f.name].set(val);
          errorSignals[f.name].set(null);
          touchedSignals[f.name].set(false);
        }
        submitting.set(false);
      },
    };
  }

  function AutoForm(formOrSchema, props) {
    const p = props || {};
    const isController = formOrSchema && typeof formOrSchema.get === "function" && formOrSchema.schema;
    const schema = isController ? formOrSchema.schema : formOrSchema;
    const fields = (schema && Array.isArray(schema.fields)) ? schema.fields : [];
    const children = [];
    if (schema && schema.title) {
      children.push(title(schema.title, { key: "form-title" }));
    }
    for (let i = 0; i < fields.length; i += 1) {
      const f = fields[i];
      const val = isController ? formOrSchema.get(f.name) : f.defaultValue;
      const err = isController ? formOrSchema.error(f.name) : null;
      const rowChildren = [];
      if (f.kind === "boolean" || f.kind === "checkbox") {
        rowChildren.push(
          checkbox({
            key: "ctrl-" + f.name,
            name: f.label,
            checked: Boolean(val),
            onTrigger: isController
              ? function () { formOrSchema.set(f.name, !formOrSchema.get(f.name)); }
              : undefined,
          })
        );
      } else if (f.kind === "radio") {
        rowChildren.push(
          radio({
            key: "ctrl-" + f.name,
            name: f.label,
            checked: Boolean(val),
          })
        );
      } else {
        rowChildren.push(caption(f.label, { key: "lbl-" + f.name }));
        rowChildren.push(
          input({
            key: "ctrl-" + f.name,
            name: f.label,
            value: val == null ? "" : String(val),
          })
        );
      }
      if (err) {
        rowChildren.push(caption(err, { key: "err-" + f.name, color: IR.COLOR_ROLE.Danger }));
      }
      children.push(column({ key: "field-" + f.name, gap: 4 }, rowChildren));
    }
    children.push(
      button(schema && schema.submitLabel ? schema.submitLabel : "Submit", {
        key: "form-submit",
        intent: schema && schema.intent ? schema.intent : "primary",
        onTrigger: p.onSubmit
          ? function () {
              p.onSubmit(isController ? formOrSchema.values() : {});
            }
          : undefined,
      })
    );
    return column(
      Object.assign({ gap: 12, role: "generic", name: schema && schema.id ? schema.id : "form" }, p),
      children
    );
  }

  function gesture(spec) {
    return Modifier.new().gesture(spec);
  }

  function transition(spec) {
    return Modifier.new().transition(spec);
  }

  function customPaint(itemsOrCallback) {
    return Modifier.new().customPaint(itemsOrCallback);
  }

  // -------------------------------------------------------------------------
  // Thin stateless Forma-TS widget catalog wrappers (SPEC-V4-05-R2 / ADR-017)
  // -------------------------------------------------------------------------
  function restArgs(args, start) {
    const out = [];
    for (let i = start; i < args.length; i += 1) {
      if (Array.isArray(args[i])) {
        for (let j = 0; j < args[i].length; j += 1) {
          if (args[i][j] != null) out.push(args[i][j]);
        }
      } else if (args[i] != null) {
        out.push(args[i]);
      }
    }
    return out;
  }

  function nonEmptyName(p, fallback) {
    const candidates = [p.name, p.label, p.title, p.anchorLabel, fallback];
    for (let i = 0; i < candidates.length; i += 1) {
      const c = candidates[i];
      if (c != null && String(c).length > 0) return String(c);
    }
    return String(fallback || "widget");
  }

  function mergeAxStates(base, addBits, clearBits) {
    const start = base == null ? 0 : validateAxStates(base);
    const add = addBits == null ? 0 : validateAxStates(addBits);
    const clr = clearBits == null ? 0 : validateAxStates(clearBits);
    return validateAxStates((start & ~clr) | add);
  }

  function widgetBox(role, defaultName, props, defaults, children) {
    const p = props || {};
    const d = defaults || {};
    const axStates = (p.axStates != null || d.axStates != null)
      ? mergeAxStates(p.axStates, d.axStates || 0, 0)
      : undefined;
    const merged = Object.assign({}, d, p, {
      role: role,
      name: nonEmptyName(p, defaultName),
      axStates: axStates,
    });
    return h("view", merged, children || []);
  }

  function widgetOverlay(overlayKind, overlayRole, defaultName, props, defaults, children) {
    const p = props || {};
    const d = defaults || {};
    const isOpen = p.open !== undefined ? Boolean(p.open) : true;
    const name = nonEmptyName(p, defaultName);
    const mergedAx = (p.axStates != null || d.axStates != null)
      ? mergeAxStates(p.axStates, d.axStates || 0, 0)
      : undefined;
    const rootProps = {
      key: p.key,
      role: "Generic",
      name: name + " Scrim",
      direction: "column",
      surface: isOpen && d.modalScrim ? "scrim" : undefined,
    };
    if (!isOpen) return h("view", rootProps);
    const overlayProps = Object.assign({}, d, p, {
      key: undefined,
      role: overlayRole,
      name: name,
      axStates: mergedAx,
      overlayKind: overlayKind,
      onOverlayClose: p.onOverlayClose !== undefined ? p.onOverlayClose : p.onClose,
    });
    return h("view", rootProps, h("overlay", overlayProps, children || []));
  }

  function widgetActionControl(role, defaultName, props, defaults, children) {
    const p = props || {};
    const d = defaults || {};
    const axStates = mergeAxStates(p.axStates, d.axStates || 0, 0);
    const merged = Object.assign({}, d, p, {
      role: role,
      name: nonEmptyName(p, defaultName),
      axStates: axStates,
      onTrigger: p.onTrigger !== undefined ? p.onTrigger : d.onTrigger,
      disabled: p.disabled !== undefined ? p.disabled : d.disabled,
      intent: p.intent !== undefined ? p.intent : d.intent,
    });
    return h("view", merged, children || []);
  }

  function widgetTextInput(role, defaultName, props, defaults, extraChildren) {
    const p = props || {};
    const d = defaults || {};
    const name = nonEmptyName(p, defaultName);
    const axStates = mergeAxStates(p.axStates, d.axStates || 0, 0);
    const val = p.value != null ? String(p.value) : (p.query != null ? String(p.query) : "");
    const inputNode = input({
      key: "input",
      name: name,
      value: val,
      multiline: Boolean(d.multiline || p.multiline),
      height: p.height,
      onTrigger: p.onTrigger,
    });
    const kids = [inputNode].concat(extraChildren || []);
    return widgetBox(
      role,
      name,
      Object.assign({}, p, { axStates: axStates, onTrigger: undefined }),
      Object.assign({ direction: d.direction || "row", align: "center", gap: 6 }, d),
      kids
    );
  }

  function widgetItemsBar(role, defaultName, items, props, defaults, itemBuilder, extraChildren) {
    const list = Array.isArray(items) ? items : [];
    const built = [];
    for (let i = 0; i < list.length; i += 1) {
      const node = itemBuilder(list[i], i);
      if (node != null) built.push(node);
    }
    return widgetBox(role, defaultName, props, defaults, built.concat(extraChildren || []));
  }

  function widgetIcon(id, props) {
    resolveEnum(ICON_ID_MAP, id, "icon id");
    const p = props || {};
    const size = p.size == null ? 16 : p.size;
    const hasLabel = typeof p.label === "string" && p.label.length > 0;
    let mod = p.modifier instanceof Modifier ? p.modifier : Modifier.new();
    if (p.color !== undefined && p.color !== null) mod = mod.foreground(p.color);
    if (p.customPaint !== undefined && p.customPaint !== null) mod = mod.customPaint(p.customPaint);
    const viewProps = Object.assign({}, p, {
      color: undefined,
      customPaint: undefined,
      modifier: mod,
      width: size,
      height: size,
      shrink: false,
      role: hasLabel ? "Image" : "Generic",
      name: hasLabel ? p.label : "",
    });
    return h("view", viewProps);
  }

  function Accordion(props) {
    const p = props || {};
    const expanded = Boolean(p.expanded);
    const label = nonEmptyName(p, "Accordion");
    const hdrAx = mergeAxStates(p.axStates, expanded ? IR.AX_STATE.EXPANDED : 0, 0);
    const hdr = widgetActionControl(
      "Button",
      label,
      { key: "header", name: label, axStates: hdrAx, onTrigger: p.onToggle || p.onTrigger },
      { direction: "row", align: "center", gap: 8 },
      [text(p.title != null ? String(p.title) : label, { key: "title" })]
    );
    const kids = expanded ? [hdr].concat(restArgs(arguments, 1)) : [hdr];
    return widgetBox("Generic", label, Object.assign({}, p, { axStates: hdrAx, onTrigger: undefined }), { direction: "column", gap: 4 }, kids);
  }

  function AdaptiveShell(props) {
    const p = props || {};
    const dir = (p.direction === "row" || p.direction === "column") ? p.direction : (p.compact ? "column" : "row");
    return widgetBox("Generic", "AdaptiveShell", Object.assign({}, p, { direction: dir }), { gap: 8 }, restArgs(arguments, 1));
  }

  function AlertBanner(props) {
    const p = props || {};
    const kids = [];
    if (p.title != null) kids.push(title(String(p.title), { key: "title" }));
    if (p.message != null) kids.push(caption(String(p.message), { key: "message" }));
    if (typeof p.onDismiss === "function") {
      kids.push(button("Dismiss", { key: "dismiss", name: "Dismiss", onTrigger: p.onDismiss }));
    }
    return widgetBox("Alert", "AlertBanner", p, { direction: "column", gap: 4, padding: 12 }, kids.concat(restArgs(arguments, 1)));
  }

  function Avatar(props) {
    const p = props || {};
    const size = p.size == null ? 32 : p.size;
    const kids = p.initials != null ? [caption(String(p.initials), { key: "initials" })] : [];
    return widgetBox("Image", "Avatar", p, { width: size, height: size, align: "center", justify: "center" }, kids.concat(restArgs(arguments, 1)));
  }

  function AvatarGroup(props) {
    const p = props || {};
    const items = Array.isArray(p.items) ? p.items : [];
    const max = Number.isFinite(p.maxVisible) && p.maxVisible >= 0 ? Math.floor(p.maxVisible) : items.length;
    return widgetItemsBar(
      "Generic",
      "AvatarGroup",
      items.slice(0, max),
      p,
      { direction: "row", gap: 4, align: "center" },
      function (it, i) {
        const spec = typeof it === "string" ? { name: it, initials: it } : (it || {});
        return Avatar(Object.assign({ key: "av-" + i }, spec));
      },
      restArgs(arguments, 1)
    );
  }

  function Badge(props) {
    const p = props || {};
    const kids = p.label != null ? [caption(String(p.label), { key: "label" })] : [];
    return widgetBox("Generic", "Badge", p, { direction: "row", align: "center", padding: { top: 2, right: 6, bottom: 2, left: 6 } }, kids.concat(restArgs(arguments, 1)));
  }

  function BottomNavigationBar(props) {
    const p = props || {};
    return widgetItemsBar(
      "TabList",
      "BottomNavigationBar",
      p.items,
      p,
      { direction: "row", align: "center", justify: "space_around", gap: 4 },
      function (it, i) {
        const spec = typeof it === "string" ? { label: it } : (it || {});
        const label = nonEmptyName(spec, "Tab " + (i + 1));
        const active = p.active === i || (spec.id != null && p.active === spec.id);
        return widgetActionControl(
          "Tab",
          label,
          {
            key: spec.id != null ? String(spec.id) : "nav-" + i,
            name: label,
            selected: active,
            onTrigger: typeof p.onSelect === "function" ? function () { p.onSelect(spec.id != null ? spec.id : i); } : undefined,
          },
          { direction: "column", align: "center" },
          [caption(label, { key: "lbl" })]
        );
      },
      restArgs(arguments, 1)
    );
  }

  function BottomSheet(props) {
    const p = props || {};
    const kids = [];
    if (p.title != null) kids.push(title(String(p.title), { key: "sheet-title" }));
    return widgetOverlay("Sheet", "Dialog", "BottomSheet", p, { modalScrim: true, dismissOnOutside: true }, kids.concat(restArgs(arguments, 1)));
  }

  function Breadcrumb(props) {
    const p = props || {};
    return widgetItemsBar(
      "Navigation",
      "Breadcrumb",
      p.segments,
      p,
      { direction: "row", align: "center", gap: 4 },
      function (seg, i) {
        const label = String(seg == null ? "" : seg) || ("Segment " + (i + 1));
        return widgetActionControl(
          "Link",
          label,
          {
            key: "crumb-" + i,
            name: label,
            onTrigger: typeof p.onSelect === "function" ? function () { p.onSelect(i); } : undefined,
          },
          { direction: "row", align: "center" },
          [caption(label, { key: "lbl" })]
        );
      },
      restArgs(arguments, 1)
    );
  }

  function CalendarView(props) {
    const p = props || {};
    const events = Array.isArray(p.events) ? p.events : [];
    const header = caption((p.year || 2026) + "-" + (p.month || 1), { key: "cal-header" });
    const eventRows = events.map(function (ev, i) {
      const label = ev && ev.title ? String(ev.title) : ("Event " + (i + 1));
      return widgetActionControl(
        "Button",
        label,
        {
          key: "ev-" + i,
          name: label,
          onTrigger: typeof p.onSelectDay === "function" ? function () { p.onSelectDay(ev.day != null ? ev.day : i + 1); } : undefined,
        },
        { direction: "row" },
        [caption(label, { key: "lbl" })]
      );
    });
    return widgetBox("Grid", "CalendarView", p, { direction: "column", gap: 4 }, [header].concat(eventRows, restArgs(arguments, 1)));
  }

  function Card(props) {
    const p = props || {};
    const kids = [];
    if (p.title != null) kids.push(title(String(p.title), { key: "card-title" }));
    const defaults = {
      direction: "column",
      gap: 8,
      padding: 12,
      surface: "elevated",
      border: p.accentBorder ? { width: 1, color: "Accent" } : undefined,
    };
    const allKids = kids.concat(restArgs(arguments, 1));
    if (typeof p.onTrigger === "function") {
      return widgetActionControl("Button", "Card", p, defaults, allKids);
    }
    return widgetBox("Generic", "Card", p, defaults, allKids);
  }

  function Carousel(props) {
    const p = props || {};
    return widgetItemsBar(
      "Generic",
      "Carousel",
      p.items,
      p,
      { direction: "row", gap: 8, align: "center" },
      function (it, i) {
        const label = typeof it === "string" ? it : ("Slide " + (i + 1));
        return h("view", { key: "slide-" + i, role: "Generic", name: label }, [caption(label, { key: "lbl" })]);
      },
      restArgs(arguments, 1)
    );
  }

  function Chip(props) {
    const p = props || {};
    const label = nonEmptyName(p, "Chip");
    return widgetActionControl(
      "Button",
      label,
      p,
      { direction: "row", align: "center", padding: { top: 4, right: 10, bottom: 4, left: 10 } },
      [caption(p.label != null ? String(p.label) : label, { key: "lbl" })].concat(restArgs(arguments, 1))
    );
  }

  function CodeView(props) {
    const p = props || {};
    const content = p.code != null ? String(p.code) : "";
    return widgetBox("Generic", "CodeView", p, { direction: "column", padding: 8 }, [text(content, { key: "code", textRole: "Mono", multiline: true })].concat(restArgs(arguments, 1)));
  }

  function CollectionView(props, renderRow) {
    const p = props || {};
    const name = nonEmptyName(p, "CollectionView");
    const total = p.total === undefined ? 0 : (Number.isFinite(p.total) ? Math.floor(p.total) : 0);
    const height = p.height === undefined ? 320 : (Number.isFinite(p.height) ? p.height : 0);
    const rowHeight = p.rowHeight === undefined ? 40 : (Number.isFinite(p.rowHeight) ? p.rowHeight : 0);
    const scrollOffset = Number.isFinite(p.scrollOffset) ? Math.max(0, p.scrollOffset) : 0;
    const overscan = Number.isFinite(p.overscan) && p.overscan >= 0 ? Math.floor(p.overscan) : 2;
    if (total <= 0 || height <= 0 || rowHeight <= 0) {
      return widgetBox("List", name, Object.assign({}, p, { height: Math.max(0, height) }), { direction: "column" }, []);
    }
    if (typeof renderRow !== "function") {
      throw new TypeError("CollectionView requires a renderRow function");
    }
    const visibleStart = Math.floor(scrollOffset / rowHeight);
    const visibleCount = Math.ceil(height / rowHeight);
    const first = Math.max(0, Math.min(total, visibleStart - overscan));
    const end = Math.max(first, Math.min(total, visibleStart + visibleCount + overscan));
    const kids = [];
    const topPx = first * rowHeight;
    if (topPx > 0) {
      kids.push(h("view", { key: "__spacer_top", role: "Generic", name: "", height: topPx, shrink: false }));
    }
    for (let i = first; i < end; i += 1) {
      const rowNode = renderRow(i);
      if (rowNode != null) kids.push(rowNode);
    }
    const bottomPx = Math.max(0, (total - end) * rowHeight);
    if (bottomPx > 0) {
      kids.push(h("view", { key: "__spacer_bottom", role: "Generic", name: "", height: bottomPx, shrink: false }));
    }
    return widgetBox(
      "List",
      name,
      Object.assign({}, p, { height: height, scrollOffset: scrollOffset, scrollAxis: p.scrollAxis || "Vertical" }),
      { direction: "column" },
      kids
    );
  }

  function Combobox(props) {
    const p = props || {};
    const options = Array.isArray(p.options) ? p.options : [];
    const isOpen = Boolean(p.open);
    const extra = restArgs(arguments, 1);
    if (isOpen) {
      const items = options.map(function (opt, i) {
        const label = String(opt == null ? "" : opt) || ("Option " + (i + 1));
        return widgetActionControl(
          "MenuItem",
          label,
          {
            key: "opt-" + i,
            name: label,
            onTrigger: typeof p.onSelect === "function" ? function () { p.onSelect(opt, i); } : undefined,
          },
          { direction: "row" },
          [text(label, { key: "lbl" })]
        );
      });
      extra.push(h("overlay", { key: "popup", overlayKind: "Popover", role: "List", name: nonEmptyName(p, "Combobox") + " Options", modalScrim: false }, items));
    }
    return widgetTextInput(
      "ComboBox",
      "Combobox",
      p,
      { direction: "column", axStates: mergeAxStates(0, IR.AX_STATE.HAS_POPUP | (isOpen ? IR.AX_STATE.EXPANDED : 0), 0) },
      extra
    );
  }

  function CommandPalette(props) {
    const p = props || {};
    const items = Array.isArray(p.items) ? p.items : [];
    const list = items.map(function (it, i) {
      const spec = typeof it === "string" ? { label: it } : (it || {});
      const label = nonEmptyName(spec, "Command " + (i + 1));
      return widgetActionControl(
        "MenuItem",
        label,
        {
          key: spec.id != null ? String(spec.id) : "cmd-" + i,
          name: label,
          onTrigger: typeof p.onSelect === "function" ? function () { p.onSelect(spec.id != null ? spec.id : i); } : undefined,
        },
        { direction: "row" },
        [text(label, { key: "lbl" })]
      );
    });
    return widgetOverlay("Modal", "Dialog", "CommandPalette", p, { modalScrim: true, dismissOnOutside: true }, list.concat(restArgs(arguments, 1)));
  }

  function ConfirmPopover(props) {
    const p = props || {};
    const kids = [];
    if (p.title != null) kids.push(title(String(p.title), { key: "title" }));
    if (p.message != null) kids.push(caption(String(p.message), { key: "message" }));
    if (typeof p.onCancel === "function") kids.push(button("Cancel", { key: "cancel", name: "Cancel", onTrigger: p.onCancel }));
    if (typeof p.onConfirm === "function") kids.push(button("Confirm", { key: "confirm", name: "Confirm", intent: "primary", onTrigger: p.onConfirm }));
    return widgetOverlay("Popover", "Dialog", "ConfirmPopover", p, { modalScrim: false, dismissOnOutside: true }, kids.concat(restArgs(arguments, 1)));
  }

  function ContainerQueryBox(props) {
    return widgetBox("Generic", "ContainerQueryBox", props, { direction: "column" }, restArgs(arguments, 1));
  }

  function DataTable(props) {
    const p = props || {};
    const columns = Array.isArray(p.columns) ? p.columns : [];
    const rows = Array.isArray(p.rows) ? p.rows : [];
    const pad = p.compact ? 4 : 8;
    const kids = [];
    if (columns.length > 0) {
      kids.push(row(
        { key: "header", role: "Generic", name: "Header", gap: pad },
        columns.map(function (col, ci) {
          const label = String(col == null ? "" : col) || ("Col " + (ci + 1));
          return widgetActionControl(
            "Button",
            label,
            {
              key: "h-" + ci,
              name: label,
              onTrigger: typeof p.onSort === "function" ? function () { p.onSort(ci); } : undefined,
            },
            { direction: "row", padding: pad },
            [caption(label, { key: "lbl" })]
          );
        })
      ));
    }
    for (let r = 0; r < rows.length; r += 1) {
      const cells = Array.isArray(rows[r]) ? rows[r] : [];
      kids.push(row(
        {
          key: "r-" + r,
          role: "Generic",
          name: "Row " + (r + 1),
          gap: pad,
          onTrigger: typeof p.onRowClick === "function" ? function () { p.onRowClick(r); } : undefined,
        },
        cells.map(function (cell, ci) {
          return text(cell == null ? "" : String(cell), { key: "c-" + r + "-" + ci });
        })
      ));
    }
    return widgetBox("Grid", "DataTable", p, { direction: "column", gap: pad }, kids.concat(restArgs(arguments, 1)));
  }

  function DatePicker(props) {
    const p = props || {};
    const label = (p.year || 2026) + "-" + (p.month || 1);
    return widgetBox("Generic", "DatePicker", p, { direction: "column", gap: 4 }, [caption(label, { key: "date" })].concat(restArgs(arguments, 1)));
  }

  function Divider(props) {
    const p = props || {};
    const thickness = p.thickness == null ? 1 : p.thickness;
    const isVert = p.orientation === "vertical";
    const defaults = isVert
      ? { width: thickness, background: p.color || "Border" }
      : { height: thickness, background: p.color || "Border" };
    return widgetBox("Generic", "Divider", Object.assign({}, p, { color: undefined }), defaults, []);
  }

  function DockTabs(props) {
    const p = props || {};
    return widgetItemsBar(
      "TabList",
      "DockTabs",
      p.tabs,
      p,
      { direction: "row", align: "center", gap: 4 },
      function (tab, i) {
        const spec = typeof tab === "string" ? { id: tab, title: tab } : (tab || {});
        const label = nonEmptyName(spec, "Tab " + (i + 1));
        const active = spec.id != null ? p.activeId === spec.id : p.activeId === i;
        return widgetActionControl(
          "Tab",
          label,
          {
            key: spec.id != null ? String(spec.id) : "dock-" + i,
            name: label,
            selected: active,
            onTrigger: typeof p.onSelect === "function" ? function () { p.onSelect(spec.id != null ? spec.id : i); } : undefined,
          },
          { direction: "row", align: "center", gap: 4 },
          [caption(label, { key: "lbl" })]
        );
      },
      restArgs(arguments, 1)
    );
  }

  function Drawer(props) {
    const p = props || {};
    const kids = [];
    if (p.title != null) kids.push(title(String(p.title), { key: "drawer-title" }));
    return widgetOverlay("Sheet", "Dialog", "Drawer", p, { modalScrim: true, dismissOnOutside: true, width: p.width }, kids.concat(restArgs(arguments, 1)));
  }

  function EmptyState(props) {
    const p = props || {};
    const kids = [];
    if (p.icon != null) kids.push(widgetIcon(p.icon, { key: "icon" }));
    if (p.title != null) kids.push(title(String(p.title), { key: "title" }));
    if (p.description != null) kids.push(caption(String(p.description), { key: "desc" }));
    return widgetBox("Generic", "EmptyState", p, { direction: "column", align: "center", gap: 8, padding: 16 }, kids.concat(restArgs(arguments, 1)));
  }

  function FileUploadDropzone(props) {
    const p = props || {};
    const name = nonEmptyName(p, "FileUploadDropzone");
    const trigger = widgetActionControl(
      "Button",
      name,
      { key: "upload-trigger", name: name, onTrigger: p.onUpload || p.onTrigger },
      { direction: "column", align: "center", gap: 4 },
      [caption(p.hint != null ? String(p.hint) : name, { key: "hint" })]
    );
    return widgetBox("Generic", name, Object.assign({}, p, { onTrigger: undefined }), { direction: "column", gap: 8, padding: 12 }, [trigger].concat(restArgs(arguments, 1)));
  }

  function FilterBar(props) {
    const p = props || {};
    return widgetItemsBar(
      "Generic",
      "FilterBar",
      p.tags,
      p,
      { direction: "row", align: "center", gap: 6 },
      function (tag, i) {
        const label = String(tag == null ? "" : tag) || ("Filter " + (i + 1));
        return Chip({
          key: "tag-" + i,
          label: label,
          name: label,
          onTrigger: typeof p.onRemove === "function" ? function () { p.onRemove(i); } : undefined,
        });
      },
      restArgs(arguments, 1)
    );
  }

  function FloatingActionButton(props) {
    const p = props || {};
    const label = nonEmptyName(p, "Action");
    return widgetActionControl(
      "Button",
      label,
      p,
      { direction: "row", align: "center", justify: "center", padding: 12 },
      [text(p.label != null ? String(p.label) : label, { key: "lbl" })].concat(restArgs(arguments, 1))
    );
  }

  function FocusScope(props) {
    const p = props || {};
    const baseMod = Modifier.new().focusTrap(Boolean(p.trapped));
    const mergedMod = p.modifier instanceof Modifier ? baseMod.merge(p.modifier) : baseMod;
    return widgetBox(
      "Generic",
      "FocusScope",
      Object.assign({}, p, { modifier: mergedMod }),
      { direction: "column" },
      restArgs(arguments, 1)
    );
  }

  function FormField(props) {
    const p = props || {};
    const kids = [];
    if (p.label != null) kids.push(caption(String(p.label), { key: "label" }));
    kids.push.apply(kids, restArgs(arguments, 1));
    if (p.error != null) kids.push(caption(String(p.error), { key: "error", color: "Danger" }));
    else if (p.helper != null) kids.push(caption(String(p.helper), { key: "helper", color: "TextMuted" }));
    const flags = (p.required ? IR.AX_STATE.REQUIRED : 0) | (p.busy ? IR.AX_STATE.BUSY : 0) | (p.error != null ? IR.AX_STATE.INVALID : 0);
    return widgetBox("Generic", "FormField", Object.assign({}, p, { axStates: mergeAxStates(p.axStates, flags, 0) }), { direction: "column", gap: 4 }, kids);
  }

  function Icon(id, props) {
    return widgetIcon(id, props);
  }

  function InlineEditableText(props) {
    const p = props || {};
    if (p.editing) {
      return widgetTextInput("TextInput", "InlineEditableText", p, { direction: "row" }, restArgs(arguments, 1));
    }
    const label = p.value != null && String(p.value).length > 0 ? String(p.value) : nonEmptyName(p, "InlineEditableText");
    return widgetActionControl("Button", label, p, { direction: "row", align: "center" }, [text(label, { key: "val" })].concat(restArgs(arguments, 1)));
  }

  function ListTile(props) {
    const p = props || {};
    const kids = [];
    if (p.title != null) kids.push(text(String(p.title), { key: "title" }));
    if (p.subtitle != null) kids.push(caption(String(p.subtitle), { key: "subtitle", color: "TextMuted" }));
    const allKids = kids.concat(restArgs(arguments, 1));
    if (typeof p.onTrigger === "function") {
      return widgetActionControl("Button", "ListTile", p, { direction: "row", align: "center", gap: 8 }, allKids);
    }
    return widgetBox("ListItem", "ListTile", p, { direction: "row", align: "center", gap: 8 }, allKids);
  }

  function LogViewer(props) {
    const p = props || {};
    return widgetItemsBar(
      "List",
      "LogViewer",
      p.entries,
      p,
      { direction: "column", gap: 2 },
      function (entry, i) {
        const line = typeof entry === "string" ? entry : (entry && entry.message ? String(entry.message) : "");
        return caption(line, { key: "log-" + i, textRole: "Mono" });
      },
      restArgs(arguments, 1)
    );
  }

  function MenuBar(props) {
    const p = props || {};
    return widgetItemsBar(
      "Navigation",
      "MenuBar",
      p.items,
      p,
      { direction: "row", align: "center", gap: 6 },
      function (it, i) {
        const spec = typeof it === "string" ? { label: it } : (it || {});
        const label = nonEmptyName(spec, "Menu " + (i + 1));
        return widgetActionControl(
          "MenuItem",
          label,
          {
            key: "menu-" + i,
            name: label,
            onTrigger: typeof p.onSelect === "function" ? function () { p.onSelect(spec.id != null ? spec.id : i); } : undefined,
          },
          { direction: "row", align: "center" },
          [caption(label, { key: "lbl" })]
        );
      },
      restArgs(arguments, 1)
    );
  }

  function ModalDialog(props) {
    const p = props || {};
    const kids = [];
    if (p.title != null) kids.push(title(String(p.title), { key: "modal-title" }));
    return widgetOverlay("Modal", "Dialog", "ModalDialog", p, { modalScrim: true, dismissOnOutside: true }, kids.concat(restArgs(arguments, 1)));
  }

  function NavigationHeader(props) {
    const p = props || {};
    const kids = [];
    if (typeof p.onBack === "function") kids.push(button("Back", { key: "back", name: "Back", onTrigger: p.onBack }));
    if (p.title != null) kids.push(title(String(p.title), { key: "title" }));
    if (p.subtitle != null) kids.push(caption(String(p.subtitle), { key: "subtitle", color: "TextMuted" }));
    return widgetBox("Navigation", "NavigationHeader", p, { direction: "row", align: "center", gap: 8 }, kids.concat(restArgs(arguments, 1)));
  }

  function NumberInput(props) {
    const p = props || {};
    const extra = [];
    if (p.prefix != null) extra.push(caption(String(p.prefix), { key: "prefix" }));
    if (p.suffix != null) extra.push(caption(String(p.suffix), { key: "suffix" }));
    return widgetTextInput("TextInput", "NumberInput", p, { direction: "row" }, extra.concat(restArgs(arguments, 1)));
  }

  function OtpInput(props) {
    return widgetTextInput("TextInput", "OtpInput", props, { direction: "row" }, restArgs(arguments, 1));
  }

  function Pagination(props) {
    const p = props || {};
    const page = Number.isFinite(p.page) ? Math.floor(p.page) : 1;
    const totalPages = Number.isFinite(p.totalPages) ? Math.max(1, Math.floor(p.totalPages)) : 1;
    const items = [];
    for (let i = 1; i <= totalPages; i += 1) items.push(i);
    return widgetItemsBar(
      "Navigation",
      "Pagination",
      items,
      p,
      { direction: "row", align: "center", gap: 4 },
      function (num) {
        return widgetActionControl(
          "Button",
          "Page " + num,
          {
            key: "page-" + num,
            name: "Page " + num,
            selected: num === page,
            onTrigger: typeof p.onChange === "function" ? function () { p.onChange(num); } : undefined,
          },
          { direction: "row", align: "center" },
          [caption(String(num), { key: "lbl" })]
        );
      },
      restArgs(arguments, 1)
    );
  }

  function Popover(props) {
    const p = props || {};
    const kids = p.content != null ? [text(String(p.content), { key: "content" })] : [];
    return widgetOverlay("Popover", "Generic", "Popover", p, { modalScrim: false, dismissOnOutside: true }, kids.concat(restArgs(arguments, 1)));
  }

  function ProgressBar(props) {
    const p = props || {};
    const ratio = Number.isFinite(p.ratio) ? Math.max(0, Math.min(1, p.ratio)) : 0;
    const kids = p.showLabel ? [caption(Math.round(ratio * 100) + "%", { key: "label" })] : [];
    return widgetBox("ProgressBar", "ProgressBar", p, { direction: "row", align: "center", gap: 8 }, kids.concat(restArgs(arguments, 1)));
  }

  function PullToRefresh(props) {
    const p = props || {};
    const axStates = mergeAxStates(p.axStates, p.refreshing ? IR.AX_STATE.BUSY : 0, 0);
    return widgetBox("Generic", "PullToRefresh", Object.assign({}, p, { axStates: axStates }), { direction: "column" }, restArgs(arguments, 1));
  }

  function RangeSlider(props) {
    return widgetActionControl("Slider", "RangeSlider", props, { direction: "row", align: "center" }, restArgs(arguments, 1));
  }

  function Rating(props) {
    const p = props || {};
    const max = Number.isFinite(p.max) && p.max > 0 ? Math.floor(p.max) : 5;
    const value = Number.isFinite(p.value) ? p.value : 0;
    const stars = [];
    for (let i = 1; i <= max; i += 1) stars.push(i);
    return widgetItemsBar(
      "Generic",
      "Rating",
      stars,
      p,
      { direction: "row", align: "center", gap: 4 },
      function (star) {
        return widgetActionControl(
          "Button",
          "Rate " + star,
          {
            key: "star-" + star,
            name: "Rate " + star,
            selected: star <= value,
            onTrigger: typeof p.onRate === "function" ? function () { p.onRate(star); } : undefined,
          },
          { direction: "row" },
          [caption(String(star), { key: "lbl" })]
        );
      },
      restArgs(arguments, 1)
    );
  }

  function ResponsiveGrid(props) {
    const p = props || {};
    return widgetBox("Generic", "ResponsiveGrid", p, { direction: "row", gap: p.gap == null ? 8 : p.gap }, restArgs(arguments, 1));
  }

  function RichEditor(props) {
    return widgetTextInput("TextInput", "RichEditor", props, { direction: "column", multiline: true }, restArgs(arguments, 1));
  }

  function SearchInput(props) {
    const p = props || {};
    const extra = [];
    if (typeof p.onClear === "function") {
      extra.push(button("Clear", { key: "clear", name: "Clear", onTrigger: p.onClear }));
    }
    return widgetTextInput("TextInput", "SearchInput", p, { direction: "row" }, extra.concat(restArgs(arguments, 1)));
  }

  function SeekBar(props) {
    return widgetActionControl("Slider", "SeekBar", props, { direction: "row", align: "center" }, restArgs(arguments, 1));
  }

  function SegmentedControl(props) {
    const p = props || {};
    const containerProps = Object.assign({}, p, { selected: undefined });
    return widgetItemsBar(
      "TabList",
      "SegmentedControl",
      p.options,
      containerProps,
      { direction: "row", align: "center", gap: 4 },
      function (opt, i) {
        const label = String(opt == null ? "" : opt) || ("Option " + (i + 1));
        return widgetActionControl(
          "Tab",
          label,
          {
            key: "seg-" + i,
            name: label,
            selected: p.selected === i,
            onTrigger: typeof p.onSelect === "function" ? function () { p.onSelect(i); } : undefined,
          },
          { direction: "row", align: "center" },
          [caption(label, { key: "lbl" })]
        );
      },
      restArgs(arguments, 1)
    );
  }

  function Select(props) {
    const p = props || {};
    const name = nonEmptyName(p, "Select");
    const options = Array.isArray(p.options) ? p.options : [];
    const selected = Number.isFinite(p.selected) ? Math.floor(p.selected) : 0;
    const isOpen = Boolean(p.open);
    const currentLabel = options[selected] != null ? String(options[selected]) : name;
    const trigger = widgetActionControl(
      "Button",
      currentLabel,
      {
        key: "trigger",
        name: currentLabel,
        axStates: mergeAxStates(p.axStates, IR.AX_STATE.HAS_POPUP | (isOpen ? IR.AX_STATE.EXPANDED : 0), 0),
        onTrigger: p.onTrigger,
      },
      { direction: "row", align: "center", gap: 6 },
      [text(currentLabel, { key: "lbl" })]
    );
    const kids = [trigger];
    if (isOpen) {
      const menuItems = options.map(function (opt, i) {
        const label = String(opt == null ? "" : opt) || ("Option " + (i + 1));
        return widgetActionControl(
          "MenuItem",
          label,
          {
            key: "opt-" + i,
            name: label,
            selected: i === selected,
            onTrigger: typeof p.onSelect === "function" ? function () { p.onSelect(i); } : undefined,
          },
          { direction: "row" },
          [text(label, { key: "lbl" })]
        );
      });
      kids.push(h("overlay", { key: "popup", overlayKind: "Popover", role: "List", name: name + " Options", modalScrim: false }, menuItems));
    }
    return widgetActionControl(
      "ComboBox",
      name,
      Object.assign({}, p, {
        selected: undefined,
        onTrigger: undefined,
        axStates: mergeAxStates(p.axStates, IR.AX_STATE.HAS_POPUP | (isOpen ? IR.AX_STATE.EXPANDED : 0), 0),
      }),
      { direction: "column" },
      kids.concat(restArgs(arguments, 1))
    );
  }

  function ShortcutRecorder(props) {
    const p = props || {};
    const label = p.combo != null && String(p.combo).length > 0 ? String(p.combo) : nonEmptyName(p, "ShortcutRecorder");
    return widgetActionControl("Button", label, p, { direction: "row", align: "center" }, [caption(label, { key: "combo" })].concat(restArgs(arguments, 1)));
  }

  function Skeleton(props) {
    const p = props || {};
    return widgetBox("Generic", "Skeleton", p, { width: p.width == null ? 120 : p.width, height: p.height == null ? 16 : p.height, cornerRadius: p.cornerRadius == null ? 4 : p.cornerRadius }, []);
  }

  function Slider(props) {
    return widgetActionControl("Slider", "Slider", props, { direction: "row", align: "center" }, restArgs(arguments, 1));
  }

  function SplitPane(props) {
    const p = props || {};
    const kids = [];
    if (p.leading != null) kids.push(p.leading);
    if (p.trailing != null) kids.push(p.trailing);
    return widgetBox("Generic", "SplitPane", p, { direction: "row", gap: 4 }, kids.concat(restArgs(arguments, 1)));
  }

  function StatusBar(props) {
    const p = props || {};
    const kids = p.text != null ? [caption(String(p.text), { key: "status-text" })] : [];
    return widgetBox("Status", "StatusBar", p, { direction: "row", align: "center", gap: 8 }, kids.concat(restArgs(arguments, 1)));
  }

  function StatusDot(props) {
    const p = props || {};
    const size = p.size == null ? 8 : p.size;
    return widgetBox("Status", "StatusDot", p, { width: size, height: size, cornerRadius: size / 2 }, []);
  }

  function Stepper(props) {
    const p = props || {};
    return widgetItemsBar(
      "Navigation",
      "Stepper",
      p.steps,
      p,
      { direction: "row", align: "center", gap: 8 },
      function (step, i) {
        const label = String(step == null ? "" : step) || ("Step " + (i + 1));
        return widgetActionControl(
          "Button",
          label,
          {
            key: "step-" + i,
            name: label,
            selected: p.current === i,
            onTrigger: typeof p.onSelect === "function" ? function () { p.onSelect(i); } : undefined,
          },
          { direction: "row", align: "center" },
          [caption(label, { key: "lbl" })]
        );
      },
      restArgs(arguments, 1)
    );
  }

  function SwipeActionRow(props) {
    const p = props || {};
    const kids = restArgs(arguments, 1);
    if (p.swipeOpen && p.actionLabel != null) {
      kids.push(button(String(p.actionLabel), { key: "swipe-action", name: String(p.actionLabel), onTrigger: p.onAction }));
    }
    return widgetBox("Generic", "SwipeActionRow", p, { direction: "row", align: "center", gap: 8 }, kids);
  }

  function Tabs(props) {
    const p = props || {};
    const containerProps = Object.assign({}, p, { selected: undefined });
    return widgetItemsBar(
      "TabList",
      "Tabs",
      p.labels,
      containerProps,
      { direction: "row", align: "center", gap: 4 },
      function (lbl, i) {
        const label = String(lbl == null ? "" : lbl) || ("Tab " + (i + 1));
        return widgetActionControl(
          "Tab",
          label,
          {
            key: "tab-" + i,
            name: label,
            selected: p.selected === i,
            onTrigger: typeof p.onSelect === "function" ? function () { p.onSelect(i); } : undefined,
          },
          { direction: "row", align: "center" },
          [caption(label, { key: "lbl" })]
        );
      },
      restArgs(arguments, 1)
    );
  }

  function ToastStack(props) {
    const p = props || {};
    const entries = Array.isArray(p.entries) ? p.entries : [];
    const items = entries.map(function (entry, i) {
      const e = typeof entry === "string" ? { text: entry } : (entry || {});
      const key = e.id != null ? String(e.id) : "toast-" + i;
      const msg = e.text != null ? String(e.text) : (e.message != null ? String(e.message) : "");
      const rowKids = [caption(msg, { key: key + "-msg" })];
      if (typeof p.onDismiss === "function") {
        rowKids.push(button("Dismiss", {
          key: key + "-dismiss",
          name: "Dismiss " + (msg || key),
          onTrigger: function () { p.onDismiss(e.id != null ? e.id : i); },
        }));
      }
      return row({ key: key, role: "Status", name: msg || "Toast", gap: 8, align: "center" }, rowKids);
    });
    return widgetOverlay(
      "Toast",
      "Status",
      "ToastStack",
      Object.assign({}, p, { open: entries.length > 0 }),
      { modalScrim: false, dismissOnOutside: false },
      items.concat(restArgs(arguments, 1))
    );
  }

  function Toggle(props) {
    const p = props || {};
    const label = nonEmptyName(p, "Toggle");
    return widgetActionControl(
      "Switch",
      label,
      p,
      { direction: "row", align: "center", gap: 8, height: 24 },
      [caption(p.label != null ? String(p.label) : label, { key: "lbl" })].concat(restArgs(arguments, 1))
    );
  }

  function ToolBar(props) {
    const p = props || {};
    return widgetItemsBar(
      "Navigation",
      "ToolBar",
      p.items,
      p,
      { direction: "row", align: "center", gap: 6 },
      function (it, i) {
        const spec = typeof it === "string" ? { label: it } : (it || {});
        const label = nonEmptyName(spec, "Tool " + (i + 1));
        return button(label, { key: spec.id != null ? String(spec.id) : "tool-" + i, name: label, onTrigger: spec.onTrigger });
      },
      restArgs(arguments, 1)
    );
  }

  function Tooltip(props) {
    const p = props || {};
    const kids = p.text != null ? [caption(String(p.text), { key: "tooltip-text" })] : [];
    return widgetOverlay("Tooltip", "Tooltip", "Tooltip", p, { modalScrim: false, dismissOnOutside: false }, kids.concat(restArgs(arguments, 1)));
  }

  function TreeView(props) {
    const p = props || {};
    return widgetItemsBar(
      "Tree",
      "TreeView",
      p.roots,
      p,
      { direction: "column", gap: 2 },
      function (node, i) {
        const spec = typeof node === "string" ? { label: node } : (node || {});
        const label = nonEmptyName(spec, "Node " + (i + 1));
        return widgetActionControl(
          "Button",
          label,
          {
            key: spec.id != null ? String(spec.id) : "node-" + i,
            name: label,
            onTrigger: typeof p.onSelect === "function" ? function () { p.onSelect(spec.id != null ? spec.id : i); } : undefined,
          },
          { direction: "row", align: "center" },
          [caption(label, { key: "lbl" })]
        );
      },
      restArgs(arguments, 1)
    );
  }

  function perf_hud(props) {
    const p = props || {};
    const d = p.diagnostics || {};
    const backend = typeof d.backend === "string" ? d.backend : "cpu";
    const level = Number.isFinite(d.renderLevel) ? d.renderLevel : 0;
    const frameUs = Number.isFinite(d.lastFrameUs) ? d.lastFrameUs : 0;
    const bufBytes = Number.isFinite(d.pixelBufferBytes) ? d.pixelBufferBytes : 0;
    const sceneBytes = Number.isFinite(d.retainedSceneBytes) ? d.retainedSceneBytes : 0;
    const summary = backend + " L" + level + " " + frameUs + "us buf=" + bufBytes + "B scene=" + sceneBytes + "B";
    return widgetBox(
      "Status",
      "perf_hud",
      p,
      { direction: "row", align: "center", padding: { top: 4, right: 8, bottom: 4, left: 8 }, background: "Surface" },
      [caption(summary, { key: "perf-hud-summary", color: "TextMuted" })].concat(restArgs(arguments, 1))
    );
  }

  const FormaTS = {
    signal,
    memo,
    computed: memo,
    effect,
    createRoot,
    h,
    column,
    row,
    stack,
    grid,
    scroll,
    text,
    title,
    caption,
    button,
    input,
    checkbox,
    radio,
    Modifier,
    mount,
    defineView,
    app: defineView,
    agentAction,
    dispatchEvents,
    dispatchActions: dispatchEvents,
    attachWebHost,
    formSchema,
    field,
    useForm,
    AutoForm,
    gesture,
    transition,
    customPaint,
    snapshotSignals,
    restoreSignals,
    Accordion,
    AdaptiveShell,
    AlertBanner,
    Avatar,
    AvatarGroup,
    Badge,
    BottomNavigationBar,
    BottomSheet,
    Breadcrumb,
    CalendarView,
    Card,
    Carousel,
    Chip,
    CodeView,
    CollectionView,
    Combobox,
    CommandPalette,
    ConfirmPopover,
    ContainerQueryBox,
    DataTable,
    DatePicker,
    Divider,
    DockTabs,
    Drawer,
    EmptyState,
    FileUploadDropzone,
    FilterBar,
    FloatingActionButton,
    FocusScope,
    FormField,
    Icon,
    InlineEditableText,
    ListTile,
    LogViewer,
    MenuBar,
    ModalDialog,
    NavigationHeader,
    NumberInput,
    OtpInput,
    Pagination,
    Popover,
    ProgressBar,
    PullToRefresh,
    RangeSlider,
    Rating,
    ResponsiveGrid,
    RichEditor,
    SearchInput,
    SeekBar,
    SegmentedControl,
    Select,
    ShortcutRecorder,
    Skeleton,
    Slider,
    SplitPane,
    StatusBar,
    StatusDot,
    Stepper,
    SwipeActionRow,
    Tabs,
    ToastStack,
    Toggle,
    ToolBar,
    Tooltip,
    TreeView,
    perf_hud,
    _lastFlushVisitCount: function () { return lastFlushVisited; },
  };

  global.FormaTS = FormaTS;
  if (typeof module === "object" && module.exports) {
    module.exports = FormaTS;
  }
})(typeof globalThis !== "undefined" ? globalThis : this);
