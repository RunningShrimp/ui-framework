//! Forma-TS 内嵌反应式核心(显式零魔法,core-engine §7.2)。
//!
//! 与宿主桥的契约:所有变更最终经 `forma.updateNode` / `forma.tick`
//! 落到内核保留树与帧循环;审批盾由 `forma.requestApproval` /
//! `forma.confirmApproval` 对接 HITL 台账(确认仅人类通道)。

(function (global) {
  "use strict";

  var currentEffect = null;

  function tracked(fn) {
    var prev = currentEffect;
    currentEffect = fn;
    try {
      return fn();
    } finally {
      currentEffect = prev;
    }
  }

  function signal(initial) {
    var value = initial;
    var subs = new Set();
    return {
      get: function () {
        if (currentEffect) subs.add(currentEffect);
        return value;
      },
      set: function (next) {
        if (Object.is(next, value)) return;
        value = next;
        var snapshot = Array.from(subs);
        for (var i = 0; i < snapshot.length; i += 1) snapshot[i]();
      },
    };
  }

  function computed(fn) {
    var cached;
    var dirty = true;
    var bump = signal(0);
    tracked(function () {
      bump.get();
      cached = fn();
      dirty = false;
    });
    return {
      get: function () {
        if (dirty) {
          bump.get();
          cached = fn();
          dirty = false;
        }
        return cached;
      },
    };
  }

  function effect(fn) {
    tracked(fn);
  }

  function defineView(name, fn) {
    return fn;
  }

  var actions = Object.create(null);
  var pending = Object.create(null);

  function agentAction(spec) {
    if (!spec || !spec.name || typeof spec.run !== "function") {
      throw new Error("agentAction requires {name, run}");
    }
    var meta = {
      name: spec.name,
      description: spec.description || "",
      risk: spec.risk || "read_only",
    };
    actions[meta.name] = { meta: meta, run: spec.run };

    function invokeFromUser(payload) {
      return spec.run(payload || {});
    }

    // Agent 通道:Destructive 必须先经人工确认(确认才换取一次性执行)。
    function invokeFromAgent(payload) {
      if (meta.risk !== "destructive") return spec.run(payload || {});
      var id = global.forma.requestApproval(meta.name);
      if (id < 0) throw new Error(global.forma.lastError());
      pending[id] = { action: spec, payload: payload || {} };
      var err = new Error("approval_required:" + id);
      err.code = "approval_required";
      err.request = id;
      throw err;
    }

    // 人工确认通道:先核销 HITL 台账,再执行(不允许绕过台账直接跑)。
    function approve(id) {
      var rc = global.forma.confirmApproval(id);
      if (rc < 0) throw new Error(global.forma.lastError());
      var entry = pending[id];
      delete pending[id];
      if (!entry) throw new Error("no pending action for request " + id);
      return entry.action.run(entry.payload);
    }

    return {
      meta: meta,
      invokeFromUser: invokeFromUser,
      invokeFromAgent: invokeFromAgent,
      approve: approve,
    };
  }

  // ---- M3:声明式组件树(h/mount/defineView) -------------------------------
  // 契约:render 返回 vnode 树({kind, props, children});patch 只做同形更新
  // 与子节点增长(结构化删除需宿主 removeNode,属 M4);变更统一经
  // forma.updateNode/setText,不触碰内核树以外状态。

  function h(kind, props) {
    var children = Array.prototype.slice.call(arguments, 2);
    // 按钮标签可见化:label 只进无障碍名时按钮渲染成色块;同步生成一个
    // 文本子节点作为可见标签(ink 取 props.color 或 on_accent,与 DSL
    // Button 的白字同规则)。子节点数组在创建与 patch 两侧同形,不破坏
    // M4/M5 差量契约。
    if (kind === "button" && props && props.label != null && children.length === 0) {
      children.push(h("text", { role: "body", text: String(props.label), color: props.color == null ? 6 : props.color }));
    }
    return { kind: kind, props: props || {}, children: children };
  }

  function propsJson(vnode) {
    var out = {};
    var keys = Object.keys(vnode.props);
    for (var i = 0; i < keys.length; i += 1) {
      var key = keys[i];
      if (key === "text" || key === "label" || key === "key") continue;
      out[key] = vnode.props[key];
    }
    return JSON.stringify(out);
  }

  function createNode(vnode) {
    var handle = forma.createNode(vnode.kind, propsJson(vnode));
    if (handle < 0) throw new Error(forma.lastError());
    if (vnode.kind === "text") {
      var text = vnode.props.text == null ? "" : String(vnode.props.text);
      if (forma.setText(handle, text) < 0) throw new Error(forma.lastError());
    }
    var children = [];
    for (var i = 0; i < vnode.children.length; i += 1) {
      var child = createNode(vnode.children[i]);
      if (forma.appendChild(handle, child.handle) < 0) throw new Error(forma.lastError());
      children.push(child);
    }
    if (vnode.kind === "button") {
      var label = vnode.props.label;
      if (label == null && vnode.children.length && vnode.children[0].kind === "text") {
        label = vnode.children[0].props.text;
      }
      if (forma.setAccessible(handle, "button", label || "button") < 0) {
        throw new Error(forma.lastError());
      }
    }
    return { vnode: vnode, handle: handle, children: children };
  }

  // ---- M5:键控子节点差量 ------------------------------------------------
  // 规则:两侧子节点全部带唯一 key 时按 key 复用/移动/回收;否则退回索引语义。
  // key 只参与差分,不进入宿主 props(避免 createNode/updateNode 收到未知字段)。

  function childKey(vnode) {
    var props = vnode.props || {};
    return props.key == null ? null : String(props.key);
  }

  function allKeyedUnique(nodes) {
    if (!nodes.length) return false;
    var seen = {};
    for (var i = 0; i < nodes.length; i += 1) {
      var key = childKey(nodes[i]);
      if (key === null || seen[key]) return false;
      seen[key] = true;
    }
    return true;
  }

  function patchChildrenByIndex(parentHandle, oldKids, newKids) {
    var next = [];
    var common = oldKids.length < newKids.length ? oldKids.length : newKids.length;
    for (var i = 0; i < common; i += 1) {
      if (oldKids[i].vnode.kind === newKids[i].kind) {
        next.push(patchNode(oldKids[i], newKids[i]));
      } else {
        if (forma.removeNode(oldKids[i].handle) < 0) throw new Error(forma.lastError());
        next.push(insertChildAt(parentHandle, newKids[i], i));
      }
    }
    for (var j = common; j < oldKids.length; j += 1) {
      if (forma.removeNode(oldKids[j].handle) < 0) throw new Error(forma.lastError());
    }
    for (var k = oldKids.length; k < newKids.length; k += 1) {
      next.push(insertChildAt(parentHandle, newKids[k], k));
    }
    return next;
  }

  function patchChildrenKeyed(parentHandle, oldKids, newKids) {
    var byKey = {};
    for (var a = 0; a < oldKids.length; a += 1) {
      byKey[childKey(oldKids[a].vnode)] = oldKids[a];
    }
    var next = [];
    var kept = {};
    for (var b = 0; b < newKids.length; b += 1) {
      var key = childKey(newKids[b]);
      var tree = byKey[key];
      if (tree) {
        delete byKey[key];
        if (tree.vnode.kind === newKids[b].kind) {
          kept[tree.handle] = true;
          next.push(patchNode(tree, newKids[b]));
        } else {
          if (forma.removeNode(tree.handle) < 0) throw new Error(forma.lastError());
          next.push(createNode(newKids[b]));
        }
      } else {
        next.push(createNode(newKids[b]));
      }
    }
    for (var c = 0; c < oldKids.length; c += 1) {
      if (!kept[oldKids[c].handle]) {
        if (forma.removeNode(oldKids[c].handle) < 0) throw new Error(forma.lastError());
      }
    }
    var current = [];
    for (var d = 0; d < oldKids.length; d += 1) {
      if (kept[oldKids[d].handle]) current.push(oldKids[d].handle);
    }
    for (var e = 0; e < next.length; e += 1) {
      var handle = next[e].handle;
      var pos = current.indexOf(handle);
      if (pos === e) continue;
      if (forma.insertBefore(parentHandle, handle, e) < 0) throw new Error(forma.lastError());
      if (pos >= 0) current.splice(pos, 1);
      current.splice(e, 0, handle);
    }
    return next;
  }

  // 更新走「props 是完整真相」语义:未声明 intent 等价于回到 primary(EI-07),
  // 否则破坏性按钮在属性被移除后会残留键盘拦截。
  function updatePropsJson(vnode) {
    var props = JSON.parse(propsJson(vnode));
    if (props.intent == null) props.intent = "primary";
    return JSON.stringify(props);
  }

  function patchNode(tree, vnode) {
    if (tree.vnode.kind !== vnode.kind) {
      throw new Error("cannot change node kind at runtime (M3)");
    }
    if (forma.updateNode(tree.handle, updatePropsJson(vnode)) < 0) {
      throw new Error(forma.lastError());
    }
    if (vnode.kind === "text") {
      var text = vnode.props.text == null ? "" : String(vnode.props.text);
      if (forma.setText(tree.handle, text) < 0) throw new Error(forma.lastError());
    }
    var oldKids = tree.children;
    var newKids = vnode.children;
    var keyed = oldKids.length > 0 &&
      newKids.length > 0 &&
      allKeyedUnique(oldKids.map(function (kid) { return kid.vnode; })) &&
      allKeyedUnique(newKids);
    tree.children = keyed
      ? patchChildrenKeyed(tree.handle, oldKids, newKids)
      : patchChildrenByIndex(tree.handle, oldKids, newKids);
    tree.vnode = vnode;
    return tree;
  }

  function insertChildAt(parentHandle, vnode, index) {
    var child = createNode(vnode);
    if (forma.insertBefore(parentHandle, child.handle, index) < 0) {
      throw new Error(forma.lastError());
    }
    return child;
  }

  function mount(vnode) {
    var tree = createNode(vnode);
    if (forma.finish(tree.handle) < 0) throw new Error(forma.lastError());
    return {
      root: tree.handle,
      patch: function (next) {
        return patchNode(tree, next).handle;
      },
    };
  }

  function defineView(def) {
    if (!def || typeof def.render !== "function") {
      throw new Error("defineView requires {render}");
    }
    var initial = typeof def.state === "function" ? def.state() : {};
    var signals = {};
    Object.keys(initial).forEach(function (key) {
      signals[key] = signal(initial[key]);
    });
    var vm = {
      state: signals,
      set: function (key, value) {
        if (!signals[key]) throw new Error("unknown state key: " + key);
        signals[key].set(value);
      },
    };
    var tree = null;
    var mounted = false;
    var controller = {
      vm: vm,
      state: signals,
      mount: function (parent) {
        var node = createNode(def.render(vm));
        if (parent) {
          if (forma.appendChild(parent, node.handle) < 0) throw new Error(forma.lastError());
        }
        if (forma.finish(node.handle) < 0) throw new Error(forma.lastError());
        tree = node;
        mounted = true;
        return node.handle;
      },
      update: function () {
        if (!mounted) throw new Error("defineView.mount() first");
        tree = patchNode(tree, def.render(vm));
      },
    };
    // 订阅:render 读取到的信号在变更时触发重渲染(同帧内就地 patch)。
    effect(function () {
      def.render(vm);
      if (mounted) controller.update();
    });
    return controller;
  }

  global.FormaTS = {
    signal: signal,
    computed: computed,
    effect: effect,
    defineView: defineView,
    agentAction: agentAction,
    h: h,
    mount: mount,
  };
})(globalThis);
