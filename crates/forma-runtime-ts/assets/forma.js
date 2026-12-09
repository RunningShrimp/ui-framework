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

  global.FormaTS = {
    signal: signal,
    computed: computed,
    effect: effect,
    defineView: defineView,
    agentAction: agentAction,
  };
})(globalThis);
