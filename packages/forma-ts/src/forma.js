//! Forma-TS 运行时核心(SSOT:`packages/forma-ts/src/forma.js`,SPEC-02-R4.2/R4.3)。
//!
//! - 响应式(`signal`/`memo`/`computed`/`effect`/`createRoot`)直接绑定 Rust
//!   `forma-kernel::ReactiveGraph`(`Owner` 级联释放、写守卫与 `MAX_REACTIVE_DEPTH` 熔断回滚)。
//! - 声明式渲染(`h`/`mount`/`defineView`/`app`)将整批变更编码为单个二进制
//!   `ArrayBuffer` 经 `forma.submitCommands(buf)` 提交至 `UiCommandExecutor`。
//! - 键控 diff 使用 `Map`/`Set`(杜绝 `{}` 原型链键名碰撞)。
//! - 交互回调经 `ActionId(u32)` 表同步派发(`onTrigger: () => ...`)。

(function (global) {
  "use strict";

  // -------------------------------------------------------------------------
  // 二进制 UiCommand 编码器(与 crates/forma-engine/src/ir.rs 逐位对齐)
  // -------------------------------------------------------------------------
  const TAG_CREATE_NODE = 1;
  const TAG_UPDATE_PROPS = 2;
  const TAG_SET_TEXT = 3;
  const TAG_INSERT_CHILD = 4;
  const TAG_REMOVE_SUBTREE = 5;
  const TAG_BIND_ACTION = 6;
  const TAG_COMMIT = 7;

  const NODE_KIND = new Map([
    ["view", 0],
    ["text", 1],
    ["button", 2],
    ["input", 3],
    ["checkbox", 4],
    ["radio", 5],
  ]);

  const DIR_BYTE = new Map([["row", 0], ["column", 1]]);
  const ALIGN_BYTE = new Map([["stretch", 0], ["start", 1], ["center", 2], ["end", 3]]);
  const JUSTIFY_BYTE = new Map([["start", 0], ["center", 1], ["end", 2], ["space_between", 3]]);
  const SURFACE_BYTE = new Map([["canvas", 0], ["elevated", 1], ["chrome", 2], ["transient", 3], ["scrim", 4]]);
  const INTENT_BYTE = new Map([["primary", 1], ["secondary", 2], ["destructive", 3]]);
  const ROLE_BYTE = new Map([
    ["generic", 0], ["Generic", 0],
    ["button", 1], ["Button", 1],
    ["input", 2], ["TextInput", 2],
    ["switch", 3], ["Switch", 3],
    ["checkbox", 4], ["Checkbox", 4],
    ["radio", 5], ["Radio", 5],
    ["link", 6], ["Link", 6],
    ["slider", 7], ["Slider", 7],
    ["tab", 8], ["Tab", 8],
    ["tabpanel", 9], ["TabPanel", 9],
    ["dialog", 10], ["Dialog", 10],
    ["image", 11], ["Image", 11],
    ["text", 12], ["Text", 12],
    ["heading", 13], ["Heading", 13],
    ["list", 14], ["List", 14],
    ["listitem", 15], ["ListItem", 15],
    ["navigation", 16], ["Navigation", 16],
    ["progressbar", 17], ["progress_bar", 17], ["ProgressBar", 17],
    ["alert", 18], ["Alert", 18],
    ["menu", 19], ["Menu", 19],
    ["menuitem", 20], ["menu_item", 20], ["MenuItem", 20],
    ["tree", 21], ["Tree", 21],
    ["grid", 22], ["Grid", 22],
    ["combobox", 23], ["combo_box", 23], ["ComboBox", 23],
    ["tooltip", 24], ["Tooltip", 24],
    ["tablist", 25], ["tab_list", 25], ["TabList", 25],
    ["status", 26], ["Status", 26],
  ]);

  const COLOR_ROLE_BYTE = new Map([
    ["background", 0],
    ["surface", 1],
    ["elevated", 2],
    ["text", 3],
    ["text_muted", 4], ["textMuted", 4],
    ["accent", 5],
    ["on_accent", 6], ["onAccent", 6],
    ["danger", 7],
    ["border", 8],
    ["focus_ring", 9], ["focusRing", 9],
    ["success", 10],
    ["warning", 11],
    ["info", 12],
  ]);

  // 文本排版令牌(与 DefaultPack.tokens().type_scale 对齐)
  const TEXT_METRICS = new Map([
    ["title", [20, 600, 28]],
    ["body", [14, 400, 20]],
    ["caption", [12, 400, 17]],
  ]);

  function utf8Encode(str) {
    const out = [];
    for (let i = 0; i < str.length; i += 1) {
      let code = str.charCodeAt(i);
      if (code < 0x80) {
        out.push(code);
      } else if (code < 0x800) {
        out.push(0xc0 | (code >> 6), 0x80 | (code & 0x3f));
      } else if (code >= 0xd800 && code <= 0xdbff && i + 1 < str.length) {
        const next = str.charCodeAt(i + 1);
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

  class CmdBatch {
    constructor() {
      this.bytes = new Uint8Array(256);
      this.view = new DataView(this.bytes.buffer);
      this.pos = 9;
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

    u8(v) { this.ensure(1); this.bytes[this.pos++] = v & 0xff; }
    u16(v) { this.ensure(2); this.view.setUint16(this.pos, v, true); this.pos += 2; }
    u32(v) { this.ensure(4); this.view.setUint32(this.pos, v >>> 0, true); this.pos += 4; }
    f32(v) { this.ensure(4); this.view.setFloat32(this.pos, v, true); this.pos += 4; }

    str(s) {
      const encoded = utf8Encode(String(s));
      this.u32(encoded.length);
      this.ensure(encoded.length);
      for (let i = 0; i < encoded.length; i += 1) this.bytes[this.pos + i] = encoded[i];
      this.pos += encoded.length;
    }

    optStr(s) {
      if (s == null) { this.u8(0); return; }
      this.u8(1);
      this.str(s);
    }

    optF32(v) {
      if (v == null) { this.u8(0); return; }
      this.u8(1);
      this.f32(v);
    }

    createNode(id, kind, key) {
      const kindByte = NODE_KIND.get(kind);
      if (kindByte === undefined) throw new Error("unknown node kind '" + kind + "'");
      this.u8(TAG_CREATE_NODE);
      this.u32(id);
      this.u8(kindByte);
      this.optStr(key == null ? null : String(key));
      this.count += 1;
    }

    updateProps(id, patch) {
      this.u8(TAG_UPDATE_PROPS);
      this.u32(id);
      let mask = 0;
      if ("width" in patch) mask |= 1 << 0;
      if ("height" in patch) mask |= 1 << 1;
      if ("minHeight" in patch) mask |= 1 << 2;
      if ("padding" in patch) mask |= 1 << 3;
      if ("gap" in patch) mask |= 1 << 4;
      if ("direction" in patch) mask |= 1 << 5;
      if ("align" in patch) mask |= 1 << 6;
      if ("justify" in patch) mask |= 1 << 7;
      if ("overflowHidden" in patch) mask |= 1 << 8;
      if ("flexShrink" in patch) mask |= 1 << 9;
      if ("scrollOffset" in patch) mask |= 1 << 10;
      if ("background" in patch) mask |= 1 << 11;
      if ("color" in patch) mask |= 1 << 12;
      if ("surface" in patch) mask |= 1 << 13;
      if ("fontSize" in patch) mask |= 1 << 14;
      if ("fontWeight" in patch) mask |= 1 << 15;
      if ("lineHeight" in patch) mask |= 1 << 16;
      if ("axRole" in patch) mask |= 1 << 17;
      if ("axName" in patch) mask |= 1 << 18;
      if ("axStates" in patch) mask |= 1 << 19;
      if ("checked" in patch) mask |= 1 << 20;
      if ("selected" in patch) mask |= 1 << 21;
      if ("multiselectable" in patch) mask |= 1 << 22;
      if ("disabled" in patch) mask |= 1 << 23;
      if ("value" in patch) mask |= 1 << 24;
      if ("intent" in patch) mask |= 1 << 25;
      if ("ensureFlex" in patch) mask |= 1 << 26;
      this.u32(mask);

      if ("width" in patch) this.optF32(patch.width);
      if ("height" in patch) this.optF32(patch.height);
      if ("minHeight" in patch) this.optF32(patch.minHeight);
      if ("padding" in patch) this.f32(patch.padding);
      if ("gap" in patch) this.f32(patch.gap);
      if ("direction" in patch) this.u8(DIR_BYTE.get(patch.direction) ?? 1);
      if ("align" in patch) this.u8(ALIGN_BYTE.get(patch.align) ?? 0);
      if ("justify" in patch) this.u8(JUSTIFY_BYTE.get(patch.justify) ?? 0);
      if ("overflowHidden" in patch) this.u8(patch.overflowHidden ? 1 : 0);
      if ("flexShrink" in patch) this.f32(patch.flexShrink);
      if ("scrollOffset" in patch) this.f32(patch.scrollOffset);
      if ("background" in patch) this.writeColor(patch.background);
      if ("color" in patch) this.writeColor(patch.color);
      if ("surface" in patch) {
        if (patch.surface == null) {
          this.u8(0);
        } else {
          const sb = SURFACE_BYTE.get(patch.surface);
          if (sb === undefined) throw new Error("unknown surface '" + patch.surface + "'");
          this.u8(1);
          this.u8(sb);
        }
      }
      if ("fontSize" in patch) this.f32(patch.fontSize);
      if ("fontWeight" in patch) this.u16(patch.fontWeight);
      if ("lineHeight" in patch) this.optF32(patch.lineHeight);
      if ("axRole" in patch) {
        const rb = ROLE_BYTE.get(patch.axRole);
        if (rb === undefined) throw new Error("unknown accessible role '" + patch.axRole + "'");
        this.u8(rb);
      }
      if ("axName" in patch) this.str(patch.axName);
      if ("axStates" in patch) this.u16(patch.axStates);
      if ("checked" in patch) this.u8(patch.checked ? 1 : 0);
      if ("selected" in patch) this.u8(patch.selected ? 1 : 0);
      if ("multiselectable" in patch) this.u8(patch.multiselectable ? 1 : 0);
      if ("disabled" in patch) this.u8(patch.disabled ? 1 : 0);
      if ("value" in patch) this.str(patch.value);
      if ("intent" in patch) {
        if (patch.intent == null) {
          this.u8(0);
        } else {
          const ib = INTENT_BYTE.get(patch.intent);
          if (ib === undefined) throw new Error("unknown intent '" + patch.intent + "'");
          this.u8(ib);
        }
      }
      if ("ensureFlex" in patch) this.u8(patch.ensureFlex ? 1 : 0);
      this.count += 1;
    }

    writeColor(spec) {
      if (spec == null) { this.u8(0); return; }
      if (Array.isArray(spec) && spec.length === 4) {
        this.u8(1);
        this.u8(spec[0]); this.u8(spec[1]); this.u8(spec[2]); this.u8(spec[3]);
        return;
      }
      if (typeof spec === "string") {
        const rb = COLOR_ROLE_BYTE.get(spec);
        if (rb === undefined) throw new Error("unknown color role '" + spec + "'");
        this.u8(2);
        this.u8(rb);
        this.u8(0);
        return;
      }
      // 调色板索引 0..12 映射到全部 13 个语义 ColorRole(回退色由宿主按当前令牌集解析)。
      const role = ((spec | 0) % 13 + 13) % 13;
      this.u8(2);
      this.u8(role);
      this.u8(0);
    }

    setText(id, text, multiline) {
      this.u8(TAG_SET_TEXT);
      this.u32(id);
      this.str(text == null ? "" : String(text));
      this.u8(multiline ? 1 : 0);
      this.count += 1;
    }

    insertChild(parent, child, index) {
      this.u8(TAG_INSERT_CHILD);
      this.u32(parent);
      this.u32(child);
      if (index == null) {
        this.u8(0);
      } else {
        this.u8(1);
        this.u32(index);
      }
      this.count += 1;
    }

    removeSubtree(id) {
      this.u8(TAG_REMOVE_SUBTREE);
      this.u32(id);
      this.count += 1;
    }

    bindAction(id, actionId) {
      this.u8(TAG_BIND_ACTION);
      this.u32(id);
      this.u32(actionId);
      this.count += 1;
    }

    commit(root) {
      this.u8(TAG_COMMIT);
      this.u32(root);
      this.count += 1;
    }

    flush() {
      if (this.count === 0) return;
      this.bytes[0] = 0x46; // 'F'
      this.bytes[1] = 0x55; // 'U'
      this.bytes[2] = 0x49; // 'I'
      this.bytes[3] = 0x43; // 'C'
      this.bytes[4] = 1;
      this.view.setUint32(5, this.count, true);
      const buf = this.bytes.buffer.slice(0, this.pos);
      if (forma.submitCommands(buf) < 0) {
        throw new Error(forma.lastError());
      }
    }
  }

  // -------------------------------------------------------------------------
  // 内核驱动的响应式 API(零独立 JS 响应式图;全部经 forma.__rx* 委托 Rust)
  // -------------------------------------------------------------------------
  const rxValues = new Map();
  const rxCallbacks = new Map();
  const rxPrevValues = new Map();
  let currentOwner = 0;
  let flushActive = false;

  function createRoot(fn) {
    const owner = forma.__rxCreateOwner(currentOwner);
    if (owner < 0) throw new Error(forma.lastError());
    const dispose = function () {
      const disposed = forma.__rxDisposeOwner(owner);
      for (let i = 0; i < disposed.length; i += 1) {
        const id = disposed[i];
        rxValues.delete(id);
        rxCallbacks.delete(id);
        rxPrevValues.delete(id);
      }
    };
    const prev = currentOwner;
    currentOwner = owner;
    try {
      return fn(dispose);
    } finally {
      currentOwner = prev;
    }
  }

  function runEval(id, isMemo) {
    if (forma.__rxBeginEval(id) < 0) {
      throw new Error(forma.lastError());
    }
    const cb = rxCallbacks.get(id);
    if (!cb) {
      forma.__rxEndEval(id, false, false);
      throw new Error("Disposed");
    }
    let ok = false;
    let changed = false;
    try {
      const next = cb();
      if (isMemo) {
        const hasPrev = rxValues.has(id);
        const prev = rxValues.get(id);
        changed = !hasPrev || !Object.is(prev, next);
        rxValues.set(id, next);
      }
      ok = true;
    } finally {
      forma.__rxEndEval(id, ok, changed);
    }
  }

  function readMemo(id) {
    for (let guard = 0; guard < 128; guard += 1) {
      const res = forma.__rxPrepareReadMemo(id);
      const status = res[0];
      if (status === 3) throw new Error(forma.lastError());
      if (status === 0) return rxValues.get(id);
      if (status === 1) {
        runEval(id, true);
        return rxValues.get(id);
      }
      // status === 2: 先稳定上游 Memo
      for (let i = 1; i < res.length; i += 1) {
        readMemo(res[i]);
      }
    }
    throw new Error("ReactiveCycleDetected");
  }

  function runEffectIfDirty(id) {
    for (let guard = 0; guard < 128; guard += 1) {
      const res = forma.__rxPrepareReadMemo(id);
      const status = res[0];
      if (status === 3) throw new Error(forma.lastError());
      if (status === 0) return;
      if (status === 1) {
        runEval(id, false);
        return;
      }
      for (let i = 1; i < res.length; i += 1) {
        readMemo(res[i]);
      }
    }
    throw new Error("ReactiveCycleDetected");
  }

  function flushRx() {
    if (!forma.__rxBeginFlush()) return;
    flushActive = true;
    try {
      while (true) {
        const res = forma.__rxNextFlushBatch();
        if (res[0] === 1) {
          // 熔断回滚:恢复本帧写入的所有信号 JS 值
          for (let i = 1; i < res.length; i += 1) {
            const sigId = res[i];
            if (rxPrevValues.has(sigId)) {
              rxValues.set(sigId, rxPrevValues.get(sigId));
            }
          }
          throw new Error(forma.lastError() || "ReactiveCycleDetected");
        }
        if (res.length === 1) break;
        for (let i = 1; i < res.length; i += 1) {
          runEffectIfDirty(res[i]);
        }
      }
    } finally {
      rxPrevValues.clear();
      flushActive = false;
      forma.__rxEndFlush();
    }
  }

  function signal(initial) {
    const id = forma.__rxSignalCreate(currentOwner);
    if (id < 0) throw new Error(forma.lastError());
    rxValues.set(id, initial);
    const read = function () {
      if (forma.__rxSignalGet(id) < 0) throw new Error(forma.lastError());
      return rxValues.get(id);
    };
    const write = function (next) {
      if (forma.__rxSignalGet(id) < 0) throw new Error(forma.lastError());
      const prev = rxValues.get(id);
      if (Object.is(prev, next)) return;
      const rc = forma.__rxSignalSet(id);
      if (rc < 0) throw new Error(forma.lastError());
      if (rc > 0) {
        if (flushActive && !rxPrevValues.has(id)) {
          rxPrevValues.set(id, prev);
        }
        rxValues.set(id, next);
        flushRx();
      }
    };
    return {
      get value() { return read(); },
      set value(next) { write(next); },
      get: read,
      set: write,
    };
  }

  function memo(fn) {
    const id = forma.__rxMemoCreate(currentOwner);
    if (id < 0) throw new Error(forma.lastError());
    rxCallbacks.set(id, fn);
    const read = function () { return readMemo(id); };
    return {
      get value() { return read(); },
      get: read,
    };
  }

  function effect(fn) {
    const id = forma.__rxEffectCreate(currentOwner);
    if (id < 0) throw new Error(forma.lastError());
    rxCallbacks.set(id, fn);
    if (flushActive) {
      runEval(id, false);
    } else {
      flushRx();
    }
  }

  // -------------------------------------------------------------------------
  // ActionId 回调表(取代 pollActions 按钮中文文本匹配)
  // -------------------------------------------------------------------------
  let nextActionId = 1;
  const actionCallbacks = new Map();
  const nodeActionIds = new Map();

  function bindOrUpdateAction(batch, handle, fn) {
    if (typeof fn !== "function") return;
    let actionId = nodeActionIds.get(handle);
    const isNew = actionId === undefined;
    if (isNew) {
      actionId = nextActionId++;
      nodeActionIds.set(handle, actionId);
    }
    actionCallbacks.set(actionId, fn);
    if (isNew) {
      batch.bindAction(handle, actionId);
    }
  }

  function cleanupSubtreeActions(tree) {
    const actionId = nodeActionIds.get(tree.handle);
    if (actionId !== undefined) {
      nodeActionIds.delete(tree.handle);
      actionCallbacks.delete(actionId);
    }
    for (let i = 0; i < tree.children.length; i += 1) {
      cleanupSubtreeActions(tree.children[i]);
    }
  }

  forma.dispatchActions = function () {
    const ids = forma.__drainActionIds();
    let invoked = 0;
    for (let i = 0; i < ids.length; i += 1) {
      const cb = actionCallbacks.get(ids[i]);
      if (cb) {
        cb();
        invoked += 1;
      }
    }
    return invoked;
  };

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
      if (meta.risk !== "destructive") return spec.run(payload || {});
      const id = global.forma.requestApproval(meta.name);
      if (id < 0) throw new Error(global.forma.lastError());
      pending.set(id, { action: spec, payload: payload || {} });
      const err = new Error("approval_required:" + id);
      err.code = "approval_required";
      err.request = id;
      throw err;
    }

    function approve(id) {
      const rc = global.forma.confirmApproval(id);
      if (rc < 0) throw new Error(global.forma.lastError());
      const entry = pending.get(id);
      pending.delete(id);
      if (!entry) throw new Error("no pending action for request " + id);
      return entry.action.run(entry.payload);
    }

    return { meta, invokeFromUser, invokeFromAgent, approve };
  }

  // -------------------------------------------------------------------------
  // 声明式组件树与二进制批量挂载/补丁(h/mount/defineView/app)
  // -------------------------------------------------------------------------
  let nextNodeId = 1;

  function h(kind, props) {
    const rawChildren = Array.prototype.slice.call(arguments, 2);
    const p = props || {};
    const children = [];
    for (let i = 0; i < rawChildren.length; i += 1) {
      if (rawChildren[i] != null) children.push(rawChildren[i]);
    }
    if (kind === "button" && p.label != null && children.length === 0) {
      children.push(
        h("text", { role: "body", text: String(p.label), color: p.color == null ? 6 : p.color })
      );
    }
    if ((kind === "checkbox" || kind === "radio") && children.length === 0) {
      const checked = Boolean(p.checked);
      const disabled = Boolean(p.disabled);
      const markerBg = disabled ? [200, 200, 200, 255] : checked ? 5 : 1;
      children.push(h("view", { width: 16, height: 16, background: markerBg }));
      children.push(
        h("text", {
          role: "body",
          text: String(p.name == null ? "" : p.name),
          color: disabled ? 4 : 3,
        })
      );
    }
    if (kind === "input" && children.length === 0) {
      children.push(
        h("text", {
          role: "body",
          text: String(p.value == null ? "" : p.value),
          color: 3,
        })
      );
    }
    return { kind, props: p, children };
  }

  function buildCreatePatch(vnode) {
    const p = vnode.props || {};
    const patch = {};
    if (vnode.kind === "view") {
      patch.ensureFlex = true;
      patch.direction = p.direction === "row" ? "row" : "column";
      if (p.padding != null) patch.padding = p.padding;
      if (p.gap != null) patch.gap = p.gap;
      if (p.width != null) patch.width = p.width;
      if (p.height != null) patch.height = p.height;
      if (p.align != null) patch.align = p.align;
      if (p.justify != null) patch.justify = p.justify;
      if (p.overflow === "hidden") patch.overflowHidden = true;
      if (p.flexShrink != null) patch.flexShrink = p.flexShrink;
      else if (p.shrink === false) patch.flexShrink = 0;
      if (p.scrollOffset != null) patch.scrollOffset = p.scrollOffset;
      if (p.role != null) {
        patch.axRole = p.role;
        patch.axName = p.name == null ? "" : String(p.name);
        if (p.selected != null) patch.selected = Boolean(p.selected);
        if (p.multiselectable != null) patch.multiselectable = Boolean(p.multiselectable);
      } else if (p.name != null && String(p.name).length > 0) {
        patch.axRole = "generic";
        patch.axName = String(p.name);
      }
    } else if (vnode.kind === "text") {
      const m = TEXT_METRICS.get(p.role || "body") || TEXT_METRICS.get("body");
      patch.fontSize = m[0];
      patch.fontWeight = m[1];
      patch.lineHeight = m[2];
      if (p.width != null) patch.width = p.width;
    } else if (vnode.kind === "button") {
      patch.ensureFlex = true;
      patch.align = "center";
      patch.justify = "center";
      patch.width = p.width != null ? p.width : 120;
      patch.height = p.height != null ? p.height : 40;
      if (p.padding != null) patch.padding = p.padding;
      const label = buttonLabelOf(vnode);
      patch.axRole = "button";
      patch.axName = label || "button";
      if (p.disabled != null) patch.disabled = Boolean(p.disabled);
      if (p.selected != null) patch.selected = Boolean(p.selected);
    } else if (vnode.kind === "input") {
      const label = String(p.name != null ? p.name : (p.value != null ? p.value : ""));
      if (!label) throw new Error("form control requires non-empty value/name");
      patch.ensureFlex = true;
      patch.align = "center";
      patch.gap = 6;
      patch.padding = 8;
      patch.width = p.width != null ? p.width : 200;
      patch.height = p.height != null ? p.height : 32;
      patch.axRole = "input";
      patch.axName = label;
      if (p.value != null) patch.value = String(p.value);
      if (p.disabled != null) patch.disabled = Boolean(p.disabled);
      if (p.checked != null) patch.checked = Boolean(p.checked);
      if (p.selected != null) patch.selected = Boolean(p.selected);
    } else if (vnode.kind === "checkbox" || vnode.kind === "radio") {
      const label = String(p.name != null ? p.name : "");
      if (!label) throw new Error("form control requires non-empty value/name");
      patch.ensureFlex = true;
      patch.align = "center";
      patch.gap = 8;
      patch.height = p.height != null ? p.height : 24;
      patch.axRole = vnode.kind;
      patch.axName = label;
      patch.checked = Boolean(p.checked);
      patch.disabled = Boolean(p.disabled);
      if (p.selected != null) patch.selected = Boolean(p.selected);
    }
    if (p.background !== undefined) patch.background = p.background;
    if (p.color !== undefined && vnode.kind === "text") patch.color = p.color;
    if (p.surface !== undefined) patch.surface = p.surface;
    patch.intent = p.intent == null ? null : p.intent;
    return patch;
  }

  function buttonLabelOf(vnode) {
    if (vnode.props && vnode.props.label != null) return String(vnode.props.label);
    if (vnode.children.length > 0 && vnode.children[0].kind === "text") {
      return vnode.children[0].props.text == null ? "" : String(vnode.children[0].props.text);
    }
    return "";
  }

  function emitCreateSubtree(batch, vnode) {
    const handle = nextNodeId++;
    const key = vnode.props && vnode.props.key != null ? String(vnode.props.key) : null;
    batch.createNode(handle, vnode.kind, key);
    batch.updateProps(handle, buildCreatePatch(vnode));
    if (vnode.kind === "text") {
      batch.setText(handle, vnode.props.text == null ? "" : String(vnode.props.text), false);
    }
    const children = [];
    for (let i = 0; i < vnode.children.length; i += 1) {
      const child = emitCreateSubtree(batch, vnode.children[i]);
      batch.insertChild(handle, child.handle, null);
      children.push(child);
    }
    if (vnode.props && typeof vnode.props.onTrigger === "function") {
      bindOrUpdateAction(batch, handle, vnode.props.onTrigger);
    }
    return { vnode, handle, children };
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

  function emitPatchChildrenByIndex(batch, parentHandle, oldKids, newKids) {
    const next = [];
    const common = Math.min(oldKids.length, newKids.length);
    for (let i = 0; i < common; i += 1) {
      if (oldKids[i].vnode.kind === newKids[i].kind) {
        next.push(emitPatchNode(batch, oldKids[i], newKids[i]));
      } else {
        cleanupSubtreeActions(oldKids[i]);
        batch.removeSubtree(oldKids[i].handle);
        const child = emitCreateSubtree(batch, newKids[i]);
        batch.insertChild(parentHandle, child.handle, i);
        next.push(child);
      }
    }
    for (let j = common; j < oldKids.length; j += 1) {
      cleanupSubtreeActions(oldKids[j]);
      batch.removeSubtree(oldKids[j].handle);
    }
    for (let k = oldKids.length; k < newKids.length; k += 1) {
      const child = emitCreateSubtree(batch, newKids[k]);
      batch.insertChild(parentHandle, child.handle, k);
      next.push(child);
    }
    return next;
  }

  function emitPatchChildrenKeyed(batch, parentHandle, oldKids, newKids) {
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
          next.push(emitPatchNode(batch, tree, newKids[b]));
        } else {
          cleanupSubtreeActions(tree);
          batch.removeSubtree(tree.handle);
          const created = emitCreateSubtree(batch, newKids[b]);
          batch.insertChild(parentHandle, created.handle, null);
          next.push(created);
        }
      } else {
        const created = emitCreateSubtree(batch, newKids[b]);
        batch.insertChild(parentHandle, created.handle, null);
        next.push(created);
      }
    }
    for (let c = 0; c < oldKids.length; c += 1) {
      if (!kept.has(oldKids[c].handle)) {
        cleanupSubtreeActions(oldKids[c]);
        batch.removeSubtree(oldKids[c].handle);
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

  function emitPatchNode(batch, tree, vnode) {
    if (tree.vnode.kind !== vnode.kind) {
      throw new Error("cannot change node kind at runtime");
    }
    batch.updateProps(tree.handle, buildCreatePatch(vnode));
    if (vnode.kind === "text") {
      batch.setText(tree.handle, vnode.props.text == null ? "" : String(vnode.props.text), false);
    }
    if (vnode.props && typeof vnode.props.onTrigger === "function") {
      bindOrUpdateAction(batch, tree.handle, vnode.props.onTrigger);
    }
    const oldKids = tree.children;
    const newKids = vnode.children;
    const keyed =
      oldKids.length > 0 &&
      newKids.length > 0 &&
      allKeyedUnique(oldKids.map(function (kid) { return kid.vnode; })) &&
      allKeyedUnique(newKids);
    tree.children = keyed
      ? emitPatchChildrenKeyed(batch, tree.handle, oldKids, newKids)
      : emitPatchChildrenByIndex(batch, tree.handle, oldKids, newKids);
    tree.vnode = vnode;
    return tree;
  }

  function mount(vnode, parent) {
    const batch = new CmdBatch();
    const tree = emitCreateSubtree(batch, vnode);
    if (parent != null && parent > 0) {
      batch.insertChild(parent, tree.handle, null);
    }
    batch.commit(tree.handle);
    batch.flush();
    return {
      root: tree.handle,
      patch: function (next) {
        const patchBatch = new CmdBatch();
        const updated = emitPatchNode(patchBatch, tree, next);
        patchBatch.commit(updated.handle);
        patchBatch.flush();
        return updated.handle;
      },
      unmount: function () {
        cleanupSubtreeActions(tree);
        const rmBatch = new CmdBatch();
        rmBatch.removeSubtree(tree.handle);
        rmBatch.flush();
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
      signals[key] = signal(initial[key]);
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
      mount: function (parent) {
        if (mounted && tree) return tree.handle;
        let rootHandle = -1;
        disposeView = createRoot(function (dispose) {
          effect(function () {
            // 首帧与后续更新均在同一 effect 内单次执行 render(消除 defineView 双重渲染)。
            const nextVnode = def.render(vm);
            const batch = new CmdBatch();
            if (!mounted) {
              tree = emitCreateSubtree(batch, nextVnode);
              if (parent != null && parent > 0) {
                batch.insertChild(parent, tree.handle, null);
              }
              batch.commit(tree.handle);
              batch.flush();
              mounted = true;
              rootHandle = tree.handle;
            } else {
              tree = emitPatchNode(batch, tree, nextVnode);
              batch.commit(tree.handle);
              batch.flush();
            }
          });
          return dispose;
        });
        return rootHandle;
      },
      update: function () {
        if (!mounted || !tree) throw new Error("defineView.mount() first");
        const batch = new CmdBatch();
        tree = emitPatchNode(batch, tree, def.render(vm));
        batch.commit(tree.handle);
        batch.flush();
      },
      unmount: function () {
        if (disposeView) {
          disposeView();
          disposeView = null;
        }
        if (mounted && tree) {
          cleanupSubtreeActions(tree);
          const batch = new CmdBatch();
          batch.removeSubtree(tree.handle);
          batch.flush();
          tree = null;
          mounted = false;
        }
      },
    };
    return controller;
  }

  global.FormaTS = {
    signal,
    memo,
    computed: memo,
    effect,
    createRoot,
    defineView,
    app: defineView,
    agentAction,
    h,
    mount,
    dispatchActions: forma.dispatchActions,
  };
})(globalThis);
