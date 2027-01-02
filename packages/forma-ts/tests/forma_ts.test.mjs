import test, { afterEach } from "node:test";
import assert from "node:assert/strict";

import {
  FormaTS,
  signal,
  computed,
  effect,
  createRoot,
  button,
  column,
  text,
  mount,
  agentAction,
  dispatchEvents,
  attachWebHost,
} from "../src/index.mjs";

const IR = globalThis.FormaIR;

function encodeFuevFrame(entries) {
  const bytes = [];
  const pushU32 = (v) => {
    const n = v >>> 0;
    bytes.push(n & 0xff, (n >>> 8) & 0xff, (n >>> 16) & 0xff, (n >>> 24) & 0xff);
  };
  const pushU64Big = (v) => {
    const bi = BigInt(v);
    pushU32(Number(bi & 0xffffffffn));
    pushU32(Number((bi >> 32n) & 0xffffffffn));
  };
  const pushF32 = (v) => {
    const buf = new ArrayBuffer(4);
    new DataView(buf).setFloat32(0, v, true);
    bytes.push(...new Uint8Array(buf));
  };

  bytes.push(...IR.FUEV_MAGIC, IR.FUEV_VERSION, IR.FUEV_FLAGS_DEFAULT);
  pushU32(entries.length);

  for (const ev of entries) {
    switch (ev.tag) {
      case "Command":
        bytes.push(IR.EVENT_TAG.Command);
        pushU64Big(ev.command);
        break;
      case "Callback":
        bytes.push(IR.EVENT_TAG.Callback);
        pushU32(ev.callback);
        break;
      case "Drag":
        bytes.push(IR.EVENT_TAG.Drag);
        pushU32(ev.node);
        bytes.push(ev.phase & 0xff);
        pushF32(ev.dx);
        pushF32(ev.dy);
        break;
      case "OverlayClosed":
        bytes.push(IR.EVENT_TAG.OverlayClosed);
        pushU32(ev.node);
        break;
      case "KeyShortcut":
        bytes.push(IR.EVENT_TAG.KeyShortcut);
        pushU64Big(ev.command);
        break;
      default:
        throw new Error(`unexpected test event tag: ${ev.tag}`);
    }
  }
  return new Uint8Array(bytes);
}

afterEach(() => {
  delete globalThis.forma;
});

test("reactive diamond evaluates computed and effect exactly once per write", () => {
  createRoot((dispose) => {
    const source = signal(2);
    const left = computed(() => source.get() * 2);
    const right = computed(() => source.get() + 10);

    let sumRuns = 0;
    const sum = computed(() => {
      sumRuns += 1;
      return left.get() + right.get();
    });

    const observed = [];
    effect(() => {
      observed.push(sum.get());
    });

    assert.deepEqual(observed, [16]);
    assert.equal(sumRuns, 1);

    source.set(5);
    assert.deepEqual(observed, [16, 25]);
    assert.equal(sumRuns, 2);

    source.set(5);
    assert.deepEqual(observed, [16, 25]);
    assert.equal(sumRuns, 2);

    let disposeInner;
    const innerObserved = [];
    createRoot((innerDispose) => {
      disposeInner = innerDispose;
      effect(() => {
        innerObserved.push(sum.get());
      });
    });
    assert.deepEqual(innerObserved, [25]);
    disposeInner();
    source.set(9);
    assert.deepEqual(observed, [16, 25, 37]);
    assert.deepEqual(innerObserved, [25]);
    assert.equal(sumRuns, 3);

    dispose();
    assert.throws(() => source.set(10), /Disposed/);
  });
});

test("reactive cycle guard throws ReactiveCycleDetected and rolls back signals", () => {
  createRoot((dispose) => {
    let selfRef;
    selfRef = computed(() => selfRef.get() + 1);
    assert.throws(() => selfRef.get(), (err) => err.code === "ReactiveCycleDetected");
    dispose();
  });

  createRoot((dispose) => {
    const a = signal(0);
    const b = signal(0);
    let effectRuns = 0;

    effect(() => {
      effectRuns += 1;
      const va = a.get();
      if (va > 0) b.set(va + 1);
    });
    effect(() => {
      const vb = b.get();
      if (vb > 0) a.set(vb + 1);
    });

    assert.equal(effectRuns, 1);
    assert.throws(() => a.set(1), (err) => err.code === "ReactiveCycleDetected");
    // Flush-internal write `b.set(...)` must roll back cleanly on cycle detection.
    assert.equal(b.get(), 0);
    dispose();
  });
});

test("FUIC v2 encoder emits exact header, UTF-8 text, and fails closed on invalid inputs", () => {
  const batch = new IR.FuicBatch();
  batch
    .createNode(1, IR.NODE_KIND.View, "root")
    .setModifiers(1, IR.MODIFIER_MODE.Replace, [
      { op: "Width", value: { kind: "Fixed", value: 240 } },
      { op: "Background", value: { kind: "Literal", rgba: [15, 23, 42, 255] } },
      { op: "AxRole", value: IR.ROLE.Generic },
      { op: "AxName", value: "Root" },
    ])
    .createNode(2, IR.NODE_KIND.Text, null)
    .setText(2, "Forma·测试", IR.TEXT_ROLE.Body, false)
    .insertChild(1, 2, null)
    .commit(1);

  const buf = batch.finish();
  const bytes = new Uint8Array(buf);
  const view = new DataView(buf);

  assert.deepEqual(Array.from(bytes.slice(0, 4)), Array.from(IR.FUIC_MAGIC));
  assert.equal(view.getUint8(4), IR.FUIC_VERSION);
  assert.equal(view.getUint8(5), IR.FUIC_FLAGS_DEFAULT);
  assert.equal(view.getUint32(6, true), 6);
  assert.equal(bytes[IR.FUIC_HEADER_LEN], IR.CMD_TAG.CreateNode);

  // Verify encoded UTF-8 bytes appear intact in the payload.
  const utf8Sample = new TextEncoder().encode("Forma·测试");
  const hay = Buffer.from(bytes);
  assert.ok(hay.includes(Buffer.from(utf8Sample)));

  // Reject invalid inputs fail-closed.
  assert.throws(() =>
    new IR.FuicBatch().setModifiers(1, IR.MODIFIER_MODE.Replace, [
      { op: "Width", value: { kind: "Fixed", value: Number.NaN } },
    ]),
  );
  assert.throws(() =>
    new IR.FuicBatch().setModifiers(1, IR.MODIFIER_MODE.Replace, [
      { op: "Opacity", value: 1.5 },
    ]),
  );
  assert.throws(() =>
    new IR.FuicBatch().setModifiers(1, IR.MODIFIER_MODE.Replace, [
      { op: "AxStates", set: 0x8000, clear: 0 },
    ]),
  );
  assert.throws(() =>
    new IR.FuicBatch().setModifiers(1, IR.MODIFIER_MODE.Replace, [
      {
        op: "WhenState",
        state: IR.VISUAL_STATE.Focused,
        ops: [
          {
            op: "WhenState",
            state: IR.VISUAL_STATE.Hovered,
            ops: [{ op: "WhenState", state: IR.VISUAL_STATE.Pressed, ops: [] }],
          },
        ],
      },
    ]),
  );
});

test("FUEV v2 decoder validates wire invariants and dispatchEvents invokes handlers", () => {
  const submitted = [];
  let pendingEventFrame = new Uint8Array(0);
  attachWebHost({
    submit_fuic(bytes) {
      submitted.push(bytes.slice());
      return 1;
    },
    drain_events() {
      const out = pendingEventFrame;
      pendingEventFrame = new Uint8Array(0);
      return out;
    },
  });

  const hits = [];
  const view = column(
    {
      name: "panel",
      modifier: FormaTS.Modifier.new()
        .command(77, (ev) => hits.push(["cmd", ev.command]))
        .shortcut({ primary: true, key: "Enter", command: 88, handler: (ev) => hits.push(["key", ev.command]) }),
      onDrag: (ev) => hits.push(["drag", ev.node, ev.phase, ev.dx, ev.dy]),
      onOverlayClose: (ev) => hits.push(["overlay", ev.node]),
    },
    button("Click", { onTrigger: () => hits.push(["click"]) }),
    text("Hello"),
  );

  const mounted = mount(view);
  assert.equal(submitted.length, 1);
  assert.deepEqual(Array.from(submitted[0].slice(0, 4)), Array.from(IR.FUIC_MAGIC));
  assert.equal(submitted[0][4], IR.FUIC_VERSION);

  pendingEventFrame = encodeFuevFrame([
    { tag: "Callback", callback: 1 },
    { tag: "Command", command: 77 },
    { tag: "KeyShortcut", command: 88 },
    { tag: "Drag", node: mounted.root, phase: 1, dx: 4.5, dy: -2.0 },
    { tag: "OverlayClosed", node: mounted.root },
  ]);

  const invoked = dispatchEvents();
  assert.equal(invoked, 5);
  assert.deepEqual(hits, [
    ["click"],
    ["cmd", 77],
    ["key", 88],
    ["drag", mounted.root, 1, 4.5, -2.0],
    ["overlay", mounted.root],
  ]);

  // Verify BigInt decoding above Number.MAX_SAFE_INTEGER.
  const bigCmd = 0x123456789abcdef0n;
  const decodedBig = IR.decodeEvents(encodeFuevFrame([{ tag: "Command", command: bigCmd }]));
  assert.equal(decodedBig[0].command, bigCmd);

  // Reject malformed FUEV frames.
  assert.throws(() => IR.decodeEvents(new Uint8Array([0, 1, 2])));
  assert.throws(() => IR.decodeEvents(new Uint8Array([...IR.FUEV_MAGIC, 1, 0, 0, 0, 0, 0])));
  assert.throws(() => IR.decodeEvents(new Uint8Array([...IR.FUEV_MAGIC, 2, 1, 0, 0, 0, 0, 0])));
  assert.throws(() => IR.decodeEvents(new Uint8Array([...IR.FUEV_MAGIC, 2, 0, 1, 0, 0, 0, 0, 0])));
  assert.throws(() =>
    IR.decodeEvents(new Uint8Array([...encodeFuevFrame([]), 0xff])),
  );
  assert.throws(() =>
    IR.decodeEvents(encodeFuevFrame([{ tag: "Drag", node: 1, phase: 0, dx: Number.NaN, dy: 0 }])),
  );

  mounted.unmount();
});

test("attachWebHost wires submit, sliced drainEvents, tick, and checkWriteGuard", () => {
  let guardAllowed = true;
  let tickCalls = 0;
  let lastSubmitted = null;
  const backing = new Uint8Array([0xaa, 0xbb, ...encodeFuevFrame([{ tag: "Command", command: 9 }]), 0xcc]);
  const slicedView = backing.subarray(2, backing.length - 1);

  const host = attachWebHost({
    submit_fuic(bytes) {
      lastSubmitted = bytes;
      return 3;
    },
    drain_events() {
      return slicedView;
    },
    tick_fuic_web_host() {
      tickCalls += 1;
    },
    check_write_guard() {
      if (!guardAllowed) throw new Error("P3 write blocked");
    },
  });

  const payload = new Uint8Array([1, 2, 3, 4]);
  assert.equal(host.submitBatch(payload), 3);
  assert.deepEqual(Array.from(lastSubmitted), [1, 2, 3, 4]);

  assert.equal(host.tick(), 0);
  assert.equal(tickCalls, 1);

  const drained = host.drainEvents();
  assert.ok(drained instanceof ArrayBuffer);
  assert.deepEqual(IR.decodeEvents(drained), [{ tag: "Command", command: 9 }]);

  createRoot((dispose) => {
    const count = signal(0);
    count.set(1);
    assert.equal(count.get(), 1);
    guardAllowed = false;
    assert.throws(() => count.set(2), (err) => err.code === "GuardViolation");
    assert.equal(count.get(), 1);
    dispose();
  });

  // Error propagation from throwing submit_fuic.
  const failingHost = attachWebHost({
    submit_fuic() {
      throw new Error("bad FUIC batch");
    },
  });
  assert.equal(failingHost.submitBatch(new Uint8Array([0])), -1);
  assert.equal(failingHost.lastError(), "bad FUIC batch");
});

test("requestApproval and pendingApprovals fail closed on invalid or missing host values", () => {
  const unavailable = attachWebHost({ submit_fuic: () => 0 });
  assert.equal(unavailable.requestApproval("delete_all"), -1);
  assert.match(unavailable.lastError(), /unavailable/i);
  assert.equal(unavailable.pendingApprovals(), 0);

  const badValues = [Number.NaN, -1, 1.5, "7", undefined];
  for (const bad of badValues) {
    const host = attachWebHost({
      submit_fuic: () => 0,
      request_approval: () => bad,
      pending_approvals: () => bad,
    });
    assert.equal(host.requestApproval("wipe"), -1, `expected -1 for ${String(bad)}`);
    assert.ok(host.lastError().length > 0, `expected lastError for ${String(bad)}`);
    assert.equal(host.pendingApprovals(), 0, `expected 0 for ${String(bad)}`);
    assert.ok(host.lastError().length > 0, `expected lastError for pending=${String(bad)}`);
  }

  const throwing = attachWebHost({
    submit_fuic: () => 0,
    request_approval() {
      throw new Error("approval bridge down");
    },
    pending_approvals() {
      throw new Error("pending query failed");
    },
  });
  assert.equal(throwing.requestApproval("drop"), -1);
  assert.equal(throwing.lastError(), "approval bridge down");
  assert.equal(throwing.pendingApprovals(), 0);
  assert.equal(throwing.lastError(), "pending query failed");

  // Valid integer request token succeeds and clears lastError.
  const validHost = attachWebHost({
    submit_fuic: () => 0,
    request_approval: () => 42,
    pending_approvals: () => 2,
  });
  assert.equal(validHost.requestApproval("purge"), 42);
  assert.equal(validHost.lastError(), "");
  assert.equal(validHost.pendingApprovals(), 2);
  assert.equal(validHost.lastError(), "");

  const destructive = agentAction({
    name: "purge",
    risk: "destructive",
    run: () => "executed",
  });
  assert.equal(destructive.invokeFromUser({}), "executed");
  assert.throws(
    () => destructive.invokeFromAgent({}),
    (err) => err.code === "approval_required" && err.request === 42,
  );
  assert.throws(() => destructive.approve(42), /Rust host/);
});

test("flushRx dirtyQueue visits only affected effect among 1000 unrelated signals", () => {
  createRoot((dispose) => {
    const signals = [];
    const effectsRun = new Array(1000).fill(0);
    const disposers = [];

    for (let i = 0; i < 1000; i += 1) {
      const s = signal(0);
      signals.push(s);
      createRoot((innerDispose) => {
        disposers.push(innerDispose);
        effect(() => {
          s.get();
          effectsRun[i] += 1;
        });
      });
    }

    signals[0].set(1);
    assert.ok(
      FormaTS._lastFlushVisitCount() <= 2,
      `expected <= 2 visited nodes, got ${FormaTS._lastFlushVisitCount()}`,
    );
    assert.equal(effectsRun[0], 2);
    assert.equal(effectsRun[999], 1);

    // Disposing one owner must not leave stale visits affecting unrelated updates.
    disposers[0]();
    signals[1].set(1);
    assert.ok(
      FormaTS._lastFlushVisitCount() <= 2,
      `expected <= 2 visited nodes after dispose, got ${FormaTS._lastFlushVisitCount()}`,
    );
    assert.equal(effectsRun[1], 2);

    // Cycle rollback via Memo -> Effect must reset participants without breaking subsequent updates.
    const a = signal(0);
    const b = signal(0);
    const ma = computed(() => a.get());
    let memoEffectRuns = 0;
    effect(() => {
      memoEffectRuns += 1;
      const v = ma.get();
      if (v > 0) b.set(v + 1);
    });
    effect(() => {
      const v = b.get();
      if (v > 0) a.set(v + 1);
    });
    assert.equal(memoEffectRuns, 1);
    assert.throws(() => a.set(1), (err) => err.code === "ReactiveCycleDetected");
    assert.equal(b.get(), 0);

    signals[2].set(1);
    assert.ok(
      FormaTS._lastFlushVisitCount() <= 2,
      `expected <= 2 visited nodes after cycle rollback, got ${FormaTS._lastFlushVisitCount()}`,
    );
    assert.equal(effectsRun[2], 2);

    dispose();
  });
});

// ---------------------------------------------------------------------------
// Wave 40 Task 2: Forma-TS Widget Catalog Parity & Behavioral Tests
// ---------------------------------------------------------------------------
const INTERACTIVE_ROLES = new Set([
  "Button",
  "TextInput",
  "Switch",
  "Checkbox",
  "Radio",
  "Link",
  "Slider",
  "Tab",
  "MenuItem",
  "ComboBox",
]);

function roleNameOf(raw) {
  if (raw == null) return null;
  if (typeof raw === "number") {
    for (const [k, v] of Object.entries(IR.ROLE)) {
      if (v === raw) return k;
    }
    return null;
  }
  const s = String(raw);
  for (const k of Object.keys(IR.ROLE)) {
    if (k === s || k.toLowerCase() === s.toLowerCase()) return k;
  }
  return null;
}

function collectInteractiveNodes(vnode, acc = []) {
  if (!vnode || typeof vnode !== "object") return acc;
  const p = vnode.props || {};
  const role = roleNameOf(p.role) || (
    vnode.kind === "button" ? "Button"
      : vnode.kind === "input" ? "TextInput"
        : vnode.kind === "checkbox" ? "Checkbox"
          : vnode.kind === "radio" ? "Radio"
            : null
  );
  if (role && INTERACTIVE_ROLES.has(role)) {
    acc.push({ kind: vnode.kind, role, name: p.name, label: p.label, value: p.value });
  }
  if (Array.isArray(vnode.children)) {
    for (const child of vnode.children) collectInteractiveNodes(child, acc);
  }
  return acc;
}

function decodeFuicModifierOps(buffer) {
  const bytes = new Uint8Array(buffer);
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  let pos = 0;
  const u8 = () => bytes[pos++];
  const u16 = () => { const v = view.getUint16(pos, true); pos += 2; return v; };
  const u32 = () => { const v = view.getUint32(pos, true); pos += 4; return v; };
  const str = () => {
    const len = u32();
    const s = new TextDecoder().decode(bytes.subarray(pos, pos + len));
    pos += len;
    return s;
  };
  const opt = (fn) => (u8() === 0 ? null : fn());
  const skipSize = () => { const k = u8(); if (k === 0 || k === 1) pos += 4; };
  const skipColor = () => { const k = u8(); if (k === 0) pos += 4; else { u8(); opt(() => { pos += 4; }); } };
  const magic = String.fromCharCode(u8(), u8(), u8(), u8());
  assert.equal(magic, "FUIC");
  const version = u8();
  assert.equal(version, 2);
  const flags = u8();
  assert.equal(flags, 0);
  const count = u32();
  assert.ok(count > 0);
  const nodes = new Map();

  const readOp = () => {
    const tag = u8();
    switch (tag) {
      case IR.MODIFIER_OP.Width:
      case IR.MODIFIER_OP.Height: skipSize(); return { tag };
      case IR.MODIFIER_OP.MinSize:
      case IR.MODIFIER_OP.MaxSize: skipSize(); skipSize(); return { tag };
      case IR.MODIFIER_OP.AspectRatio:
      case IR.MODIFIER_OP.Gap:
      case IR.MODIFIER_OP.Opacity: pos += 4; return { tag };
      case IR.MODIFIER_OP.Padding:
      case IR.MODIFIER_OP.Margin:
      case IR.MODIFIER_OP.HitSlop: pos += 16; return { tag };
      case IR.MODIFIER_OP.Direction:
      case IR.MODIFIER_OP.Clip:
      case IR.MODIFIER_OP.ActionIntent:
      case IR.MODIFIER_OP.Cursor:
      case IR.MODIFIER_OP.AxLive:
      case IR.MODIFIER_OP.Surface: return { tag, value: u8() };
      case IR.MODIFIER_OP.Flex: {
        opt(() => { pos += 4; }); opt(() => { pos += 4; }); opt(skipSize);
        let wrap = null;
        if (u8() !== 0) wrap = u8() !== 0;
        return { tag, wrap };
      }
      case IR.MODIFIER_OP.Align: opt(u8); opt(u8); opt(u8); return { tag };
      case IR.MODIFIER_OP.Scroll: {
        const axis = u8();
        let offset = null;
        opt(() => {
          offset = view.getFloat32(pos, true);
          pos += 4;
        });
        return { tag, axis, offset };
      }
      case IR.MODIFIER_OP.ZIndex: pos += 4; return { tag };
      case IR.MODIFIER_OP.ContentClamp: pos += 2; return { tag };
      case IR.MODIFIER_OP.Grid: {
        const autoFlow = u8();
        const readTracks = () => {
          const n = u16();
          const out = [];
          for (let i = 0; i < n; i += 1) {
            const k = u8();
            if (k <= 2) {
              const v = view.getFloat32(pos, true);
              pos += 4;
              out.push({ kind: k, value: v });
            } else {
              out.push({ kind: k });
            }
          }
          return out;
        };
        const columns = readTracks();
        const rows = readTracks();
        return { tag, autoFlow, columns, rows };
      }
      case IR.MODIFIER_OP.Background:
      case IR.MODIFIER_OP.Foreground: skipColor(); return { tag };
      case IR.MODIFIER_OP.Border: pos += 4; skipColor(); return { tag };
      case IR.MODIFIER_OP.CornerRadius: {
        const kind = u8();
        pos += kind === 0 ? 16 : 4;
        return { tag };
      }
      case IR.MODIFIER_OP.Shadow: pos += 20; return { tag };
      case IR.MODIFIER_OP.Command: pos += 8; return { tag };
      case IR.MODIFIER_OP.BindCallback: return { tag, event: u8(), id: u32() };
      case IR.MODIFIER_OP.Drag: u8(); pos += 4; opt(() => { pos += 8; }); opt(u32); return { tag };
      case IR.MODIFIER_OP.Shortcut: pos += 12; return { tag };
      case IR.MODIFIER_OP.AxRole: return { tag, value: u8() };
      case IR.MODIFIER_OP.AxName: return { tag, value: str() };
      case IR.MODIFIER_OP.AxStates: return { tag, set: u16(), clear: u16() };
      case IR.MODIFIER_OP.FocusOrder: pos += 2; return { tag };
      case IR.MODIFIER_OP.Focusable: return { tag, value: u8() !== 0 };
      case IR.MODIFIER_OP.FocusTrap: return { tag, value: u8() !== 0 };
      case IR.MODIFIER_OP.CustomPaint: {
        const k = u8();
        if (k === 0) {
          const n = u32();
          assert.equal(n, 0, "expected empty static customPaint items in wire decoder test");
        } else {
          u32();
        }
        return { tag, kind: k };
      }
      default:
        throw new Error(`unexpected modifier op tag 0x${tag.toString(16)}`);
    }
  };

  for (let i = 0; i < count; i += 1) {
    const cmd = u8();
    if (cmd === IR.CMD_TAG.CreateNode) {
      const id = u32();
      const kind = u8();
      const key = opt(str);
      nodes.set(id, { id, kind, key, ops: [] });
    } else if (cmd === IR.CMD_TAG.SetModifiers) {
      const id = u32();
      u8();
      const opCount = u32();
      const ops = [];
      for (let j = 0; j < opCount; j += 1) ops.push(readOp());
      if (nodes.has(id)) nodes.get(id).ops = ops;
    } else if (cmd === IR.CMD_TAG.SetText) {
      const id = u32();
      const value = str();
      const role = u16();
      const multiline = u8() !== 0;
      if (nodes.has(id)) nodes.get(id).text = { value, role, multiline };
    } else if (cmd === IR.CMD_TAG.InsertChild) {
      u32(); u32(); opt(u32);
    } else if (cmd === IR.CMD_TAG.RemoveSubtree) {
      u32();
    } else if (cmd === IR.CMD_TAG.OverlayOp) {
      u32();
      const op = u8();
      if (op === IR.OVERLAY_OP.Open) { u8(); opt(u32); u8(); u8(); }
    } else if (cmd === IR.CMD_TAG.Commit) {
      u32();
    } else {
      throw new Error(`unexpected FUIC command tag 0x${cmd.toString(16)}`);
    }
  }
  return Array.from(nodes.values());
}

test("all_widget_wrappers_emit_valid_fuic_v2_and_interactive_ax_names", () => {
  const batches = [];
  attachWebHost({
    submit_fuic(bytes) {
      batches.push(bytes.slice().buffer);
      return 0;
    },
  });

  const sampleBuilders = {
    Accordion: () => FormaTS.Accordion({ title: "Details", expanded: true }, text("Body")),
    AdaptiveShell: () => FormaTS.AdaptiveShell({ name: "Shell" }, text("Main")),
    AlertBanner: () => FormaTS.AlertBanner({ title: "Warn", message: "Check", onDismiss: () => {} }),
    Avatar: () => FormaTS.Avatar({ name: "Ada", initials: "AL" }),
    AvatarGroup: () => FormaTS.AvatarGroup({ name: "Team", items: ["A", "B"] }),
    Badge: () => FormaTS.Badge({ label: "New" }),
    BottomNavigationBar: () => FormaTS.BottomNavigationBar({ name: "Nav", items: ["Home", "Settings"], active: 0 }),
    BottomSheet: () => FormaTS.BottomSheet({ name: "Sheet", title: "Filter", open: true }),
    Breadcrumb: () => FormaTS.Breadcrumb({ name: "Path", segments: ["Home", "Docs"] }),
    CalendarView: () => FormaTS.CalendarView({ name: "Cal", year: 2026, month: 12, events: [{ day: 3, title: "Demo" }] }),
    Card: () => FormaTS.Card({ name: "Summary", title: "Summary" }, text("Body")),
    Carousel: () => FormaTS.Carousel({ name: "Slides", items: ["One", "Two"] }),
    Chip: () => FormaTS.Chip({ label: "Rust", selected: true }),
    CodeView: () => FormaTS.CodeView({ name: "Code", code: "fn main() {}" }),
    CollectionView: () => FormaTS.CollectionView({ name: "Rows", total: 10, height: 120, rowHeight: 40 }, (i) => text(`Row ${i}`, { key: `r-${i}` })),
    Combobox: () => FormaTS.Combobox({ name: "City", options: ["NYC", "SF"], query: "N", open: true }),
    CommandPalette: () => FormaTS.CommandPalette({ name: "Palette", items: ["Open", "Save"], open: true }),
    ConfirmPopover: () => FormaTS.ConfirmPopover({ name: "Confirm", title: "Delete?", open: true, onConfirm: () => {}, onCancel: () => {} }),
    ContainerQueryBox: () => FormaTS.ContainerQueryBox({ name: "Box", minWidth: 200 }),
    DataTable: () => FormaTS.DataTable({ name: "Users", columns: ["Name"], rows: [["Ada"]] }),
    DatePicker: () => FormaTS.DatePicker({ name: "Date", year: 2026, month: 12 }),
    Divider: () => FormaTS.Divider(),
    DockTabs: () => FormaTS.DockTabs({ name: "Dock", tabs: [{ id: "a", title: "A" }], activeId: "a" }),
    Drawer: () => FormaTS.Drawer({ name: "Drawer", title: "Menu", open: true }),
    EmptyState: () => FormaTS.EmptyState({ title: "Empty", description: "No items", icon: "Info" }),
    FileUploadDropzone: () => FormaTS.FileUploadDropzone({ name: "Upload", hint: "Drop file" }),
    FilterBar: () => FormaTS.FilterBar({ name: "Filters", tags: ["open"] }),
    FloatingActionButton: () => FormaTS.FloatingActionButton({ label: "Add" }),
    FocusScope: () => FormaTS.FocusScope({ name: "DialogScope", trapped: true }, button("OK")),
    FormField: () => FormaTS.FormField({ label: "Email", required: true }),
    Icon: () => FormaTS.Icon("Check", { label: "Done" }),
    InlineEditableText: () => FormaTS.InlineEditableText({ name: "Title", value: "Hello" }),
    ListTile: () => FormaTS.ListTile({ title: "Item", subtitle: "Sub" }),
    LogViewer: () => FormaTS.LogViewer({ name: "Logs", entries: ["INFO boot"] }),
    MenuBar: () => FormaTS.MenuBar({ name: "Menu", items: ["File", "Edit"] }),
    ModalDialog: () => FormaTS.ModalDialog({ name: "Modal", title: "Confirm", open: true }),
    NavigationHeader: () => FormaTS.NavigationHeader({ title: "Settings", onBack: () => {} }),
    NumberInput: () => FormaTS.NumberInput({ name: "Qty", value: "1" }),
    OtpInput: () => FormaTS.OtpInput({ name: "OTP", value: "1234", digits: 4 }),
    Pagination: () => FormaTS.Pagination({ name: "Pages", page: 1, totalPages: 3 }),
    Popover: () => FormaTS.Popover({ name: "Pop", content: "Info", open: true }),
    ProgressBar: () => FormaTS.ProgressBar({ name: "Sync", ratio: 0.5, showLabel: true }),
    PullToRefresh: () => FormaTS.PullToRefresh({ name: "PTR", refreshing: false }),
    RangeSlider: () => FormaTS.RangeSlider({ name: "Range", low: 10, high: 90 }),
    Rating: () => FormaTS.Rating({ name: "Score", value: 3, max: 5 }),
    ResponsiveGrid: () => FormaTS.ResponsiveGrid({ name: "Grid", columns: 2 }),
    RichEditor: () => FormaTS.RichEditor({ name: "Bio", value: "Hi" }),
    SearchInput: () => FormaTS.SearchInput({ name: "Search", query: "hi", onClear: () => {} }),
    SeekBar: () => FormaTS.SeekBar({ name: "Seek", currentSecs: 10, durationSecs: 60 }),
    SegmentedControl: () => FormaTS.SegmentedControl({ name: "Mode", options: ["Day", "Week"], selected: 0 }),
    Select: () => FormaTS.Select({ name: "Country", options: ["CN", "US"], selected: 0, open: true }),
    ShortcutRecorder: () => FormaTS.ShortcutRecorder({ name: "SaveKey", combo: "Cmd+S" }),
    Skeleton: () => FormaTS.Skeleton({ name: "Loading" }),
    Slider: () => FormaTS.Slider({ name: "Volume", value: 50 }),
    SplitPane: () => FormaTS.SplitPane({ name: "Split", leading: text("L"), trailing: text("R") }),
    StatusBar: () => FormaTS.StatusBar({ name: "Status", text: "Ready" }),
    StatusDot: () => FormaTS.StatusDot({ name: "Online" }),
    Stepper: () => FormaTS.Stepper({ name: "Steps", steps: ["One", "Two"], current: 0 }),
    SwipeActionRow: () => FormaTS.SwipeActionRow({ name: "Row", swipeOpen: true, actionLabel: "Archive" }),
    Tabs: () => FormaTS.Tabs({ name: "NavTabs", labels: ["A", "B"], selected: 0 }),
    ToastStack: () => FormaTS.ToastStack({ entries: [{ id: "t1", text: "Saved" }] }),
    Toggle: () => FormaTS.Toggle({ label: "Dark Mode", checked: true }),
    ToolBar: () => FormaTS.ToolBar({ name: "Tools", items: ["Save"] }),
    Tooltip: () => FormaTS.Tooltip({ anchorLabel: "Help", text: "Tip", open: true }),
    TreeView: () => FormaTS.TreeView({ name: "Files", roots: ["src"] }),
    perf_hud: () => FormaTS.perf_hud({ name: "HUD", diagnostics: { backend: "gpu", renderLevel: 2, lastFrameUs: 420, pixelBufferBytes: 1024, retainedSceneBytes: 256 } }),
  };

  assert.equal(Object.keys(sampleBuilders).length, 66);

  for (const [name, build] of Object.entries(sampleBuilders)) {
    batches.length = 0;
    const vnode = build();
    const interactive = collectInteractiveNodes(vnode);
    for (const node of interactive) {
      const hasName = (node.name != null && String(node.name).length > 0)
        || (node.label != null && String(node.label).length > 0)
        || (node.value != null && String(node.value).length > 0);
      assert.ok(hasName, `${name}: interactive ${node.role} missing non-empty name/label/value`);
    }
    mount(vnode);
    assert.equal(batches.length, 1, `${name}: expected 1 FUIC batch`);
    const bytes = new Uint8Array(batches[0]);
    assert.equal(String.fromCharCode(bytes[0], bytes[1], bytes[2], bytes[3]), "FUIC", name);
    assert.equal(bytes[4], 2, `${name}: expected FUIC v2`);
    assert.equal(bytes[5], 0, `${name}: expected flags=0`);
    const count = new DataView(batches[0]).getUint32(6, true);
    assert.ok(count > 0, `${name}: expected non-empty command batch`);
  }

  // Wire-level AxRole (0x50) / AxName (0x51) + FocusTrap (0x56) verification.
  const wireChecked = [
    ["Accordion", IR.ROLE.Button],
    ["Chip", IR.ROLE.Button],
    ["Select", IR.ROLE.ComboBox],
    ["Slider", IR.ROLE.Slider],
    ["Toggle", IR.ROLE.Switch],
    ["Tabs", IR.ROLE.TabList],
    ["Combobox", IR.ROLE.ComboBox],
    ["SearchInput", IR.ROLE.TextInput],
    ["perf_hud", IR.ROLE.Status],
  ];
  for (const [name, expectedRole] of wireChecked) {
    batches.length = 0;
    mount(sampleBuilders[name]());
    const nodes = decodeFuicModifierOps(batches[0]);
    const matched = nodes.some((n) => {
      const roleOp = n.ops.find((o) => o.tag === IR.MODIFIER_OP.AxRole);
      const nameOp = n.ops.find((o) => o.tag === IR.MODIFIER_OP.AxName);
      return roleOp && roleOp.value === expectedRole && nameOp && nameOp.value.length > 0;
    });
    assert.ok(matched, `${name}: expected wire AxRole=${expectedRole} with non-empty AxName`);
  }

  // FocusScope emits FocusTrap=true on wire.
  batches.length = 0;
  mount(sampleBuilders.FocusScope());
  const scopeNodes = decodeFuicModifierOps(batches[0]);
  assert.ok(
    scopeNodes.some((n) => n.ops.some((o) => o.tag === IR.MODIFIER_OP.FocusTrap && o.value === true)),
    "FocusScope must emit FocusTrap(true)",
  );
});

test("icon_wrapper_forwards_color_and_custom_paint_and_rejects_unknown_id", () => {
  const batches = [];
  attachWebHost({
    submit_fuic(bytes) {
      batches.push(bytes.slice().buffer);
      return 0;
    },
  });

  assert.throws(() => FormaTS.Icon("NoSuchIcon"), RangeError);
  assert.throws(() => FormaTS.Icon(999), RangeError);

  const iconNode = FormaTS.Icon("Check", { label: "Done", color: "Accent", customPaint: [] });
  assert.equal(iconNode.kind, "view");
  assert.equal(iconNode.props.role, "Image");
  assert.equal(iconNode.props.name, "Done");
  mount(iconNode);
  const nodes = decodeFuicModifierOps(batches[0]);
  assert.equal(nodes.length, 1);
  assert.ok(nodes[0].ops.some((o) => o.tag === IR.MODIFIER_OP.Foreground), "missing Foreground op");
  assert.ok(nodes[0].ops.some((o) => o.tag === IR.MODIFIER_OP.CustomPaint && o.kind === 0), "missing CustomPaint op");
});

test("collection_view_windows_rows_spacers_and_guards_bad_inputs", () => {
  const windowed = FormaTS.CollectionView(
    { name: "Items", total: 1000, height: 400, rowHeight: 40, scrollOffset: 4000, overscan: 0 },
    (i) => text(`row-${i}`, { key: `row-${i}` }),
  );
  assert.equal(windowed.props.role, "List");
  const keys = windowed.children.map((c) => c.props.key);
  assert.equal(keys[0], "__spacer_top");
  assert.equal(keys[keys.length - 1], "__spacer_bottom");
  assert.deepEqual(
    keys.slice(1, -1),
    Array.from({ length: 10 }, (_, idx) => `row-${100 + idx}`),
  );

  for (const bad of [
    { name: "Empty", total: 0, height: 200, rowHeight: 40 },
    { name: "ZeroRow", total: 10, height: 200, rowHeight: 0 },
    { name: "NaNHeight", total: 10, height: Number.NaN, rowHeight: 40 },
  ]) {
    const res = FormaTS.CollectionView(bad, (i) => text(String(i)));
    assert.equal(res.props.role, "List");
    assert.equal(res.children.length, 0);
  }

  const clamped = FormaTS.CollectionView(
    { name: "Neg", total: 5, height: 120, rowHeight: 40, scrollOffset: -200, overscan: 0 },
    (i) => text(`r-${i}`, { key: `r-${i}` }),
  );
  assert.equal(clamped.props.scrollOffset, 0);
  assert.equal(clamped.children[0].props.key, "r-0");

  assert.throws(
    () => FormaTS.CollectionView({ name: "NoFn", total: 5, height: 120, rowHeight: 40 }),
    TypeError,
  );
});

test("overlay_widgets_patch_open_closed_without_root_kind_error", () => {
  const batches = [];
  attachWebHost({
    submit_fuic(bytes) {
      batches.push(bytes.slice().buffer);
      return 0;
    },
  });

  // Closed ModalDialog / Drawer / BottomSheet must not retain scrim surface.
  for (const name of ["ModalDialog", "Drawer", "BottomSheet"]) {
    batches.length = 0;
    const closed = FormaTS[name]({ title: name, open: false });
    assert.equal(closed.kind, "view");
    assert.equal(closed.props.surface, undefined, `${name} closed must not retain scrim surface`);
    assert.equal(closed.children.length, 0);
    mount(closed);
    const closedNodes = decodeFuicModifierOps(batches[0]);
    assert.ok(
      !closedNodes[0].ops.some((o) => o.tag === IR.MODIFIER_OP.Surface && o.value === IR.SURFACE_ROLE.Scrim),
      `${name} closed must not emit Surface::Scrim`,
    );
  }

  // ToastStack with empty entries defaults closed (no overlay child).
  const emptyToasts = FormaTS.ToastStack({ entries: [] });
  assert.equal(emptyToasts.kind, "view");
  assert.equal(emptyToasts.children.length, 0);

  // Patch open <-> closed without root kind change error.
  const openModal = FormaTS.ModalDialog({ title: "Confirm", open: true });
  assert.equal(openModal.kind, "view");
  assert.equal(openModal.children[0].kind, "overlay");
  assert.equal(openModal.props.surface, "scrim");
  const modalMount = mount(openModal);
  modalMount.patch(FormaTS.ModalDialog({ title: "Confirm", open: false }));
  modalMount.patch(FormaTS.ModalDialog({ title: "Confirm", open: true }));

  const toastMount = mount(FormaTS.ToastStack({ entries: [{ id: "1", text: "Saved" }] }));
  toastMount.patch(FormaTS.ToastStack({ entries: [] }));
  toastMount.patch(FormaTS.ToastStack({ entries: [{ id: "2", text: "Updated" }] }));
});

test("merge_ax_states_fails_closed_on_reserved_bits", () => {
  assert.throws(() => FormaTS.Accordion({ title: "A", axStates: 0x8000 }), RangeError);
  assert.throws(() => FormaTS.ModalDialog({ title: "M", open: false, axStates: 0x8000 }), RangeError);
  assert.throws(() => FormaTS.Card({ name: "C", axStates: -1 }), RangeError);
});

test("numeric_selected_does_not_leak_to_container_ax_states", () => {
  const batches = [];
  attachWebHost({
    submit_fuic(bytes) {
      batches.push(bytes.slice().buffer);
      return 0;
    },
  });

  const cases = [
    {
      name: "SegmentedControl",
      vnode: FormaTS.SegmentedControl({ name: "Mode", options: ["Day", "Week"], selected: 1 }),
      containerRole: IR.ROLE.TabList,
      childRole: IR.ROLE.Tab,
      activeName: "Week",
      inactiveName: "Day",
    },
    {
      name: "Select",
      vnode: FormaTS.Select({ name: "Country", options: ["CN", "US"], selected: 1, open: true }),
      containerRole: IR.ROLE.ComboBox,
      childRole: IR.ROLE.MenuItem,
      activeName: "US",
      inactiveName: "CN",
    },
    {
      name: "Tabs",
      vnode: FormaTS.Tabs({ name: "NavTabs", labels: ["A", "B"], selected: 1 }),
      containerRole: IR.ROLE.TabList,
      childRole: IR.ROLE.Tab,
      activeName: "B",
      inactiveName: "A",
    },
  ];

  for (const c of cases) {
    batches.length = 0;
    mount(c.vnode);
    const nodes = decodeFuicModifierOps(batches[0]);
    const container = nodes.find((n) => n.ops.some((o) => o.tag === IR.MODIFIER_OP.AxRole && o.value === c.containerRole));
    assert.ok(container, `${c.name}: missing container node`);
    const containerAx = container.ops.find((o) => o.tag === IR.MODIFIER_OP.AxStates);
    assert.equal(
      containerAx ? (containerAx.set & IR.AX_STATE.SELECTED) : 0,
      0,
      `${c.name}: numeric selected leaked AX_STATE.SELECTED onto container`,
    );

    const activeChild = nodes.find((n) =>
      n.ops.some((o) => o.tag === IR.MODIFIER_OP.AxRole && o.value === c.childRole)
      && n.ops.some((o) => o.tag === IR.MODIFIER_OP.AxName && o.value === c.activeName)
    );
    assert.ok(activeChild, `${c.name}: missing active child ${c.activeName}`);
    const activeAx = activeChild.ops.find((o) => o.tag === IR.MODIFIER_OP.AxStates);
    assert.ok(
      activeAx && (activeAx.set & IR.AX_STATE.SELECTED) !== 0,
      `${c.name}: active child ${c.activeName} missing AX_STATE.SELECTED`,
    );

    const inactiveChild = nodes.find((n) =>
      n.ops.some((o) => o.tag === IR.MODIFIER_OP.AxRole && o.value === c.childRole)
      && n.ops.some((o) => o.tag === IR.MODIFIER_OP.AxName && o.value === c.inactiveName)
    );
    assert.ok(inactiveChild, `${c.name}: missing inactive child ${c.inactiveName}`);
    const inactiveAx = inactiveChild.ops.find((o) => o.tag === IR.MODIFIER_OP.AxStates);
    assert.equal(
      inactiveAx ? (inactiveAx.set & IR.AX_STATE.SELECTED) : 0,
      0,
      `${c.name}: inactive child ${c.inactiveName} should not carry AX_STATE.SELECTED`,
    );
  }
});

test("widgets_bind_onTrigger_once_and_adaptive_shell_honors_explicit_direction", () => {
  const batches = [];
  attachWebHost({
    submit_fuic(bytes) {
      batches.push(bytes.slice().buffer);
      return 0;
    },
  });

  const singleTriggerCases = [
    ["Accordion", () => FormaTS.Accordion({ title: "Details", onTrigger: () => {} })],
    ["FileUploadDropzone", () => FormaTS.FileUploadDropzone({ name: "Upload", onTrigger: () => {} })],
    ["Select", () => FormaTS.Select({ name: "Country", options: ["CN", "US"], selected: 0, open: false, onTrigger: () => {} })],
    ["SearchInput", () => FormaTS.SearchInput({ name: "Search", query: "hi", onTrigger: () => {} })],
    ["NumberInput", () => FormaTS.NumberInput({ name: "Qty", value: "1", onTrigger: () => {} })],
    ["Combobox", () => FormaTS.Combobox({ name: "City", options: ["NYC", "SF"], query: "N", open: false, onTrigger: () => {} })],
  ];

  for (const [name, build] of singleTriggerCases) {
    batches.length = 0;
    mount(build());
    const nodes = decodeFuicModifierOps(batches[0]);
    const bindCount = nodes.reduce(
      (sum, n) => sum + n.ops.filter((o) => o.tag === IR.MODIFIER_OP.BindCallback).length,
      0,
    );
    assert.equal(bindCount, 1, `${name}: expected exactly 1 BindCallback op for onTrigger`);
  }

  batches.length = 0;
  const colShell = FormaTS.AdaptiveShell({ name: "Shell", compact: false, direction: "column" }, text("Main"));
  assert.equal(colShell.props.direction, "column");
  mount(colShell);
  const colDir = decodeFuicModifierOps(batches[0])[0].ops.find((o) => o.tag === IR.MODIFIER_OP.Direction);
  assert.equal(colDir.value, IR.LAYOUT_DIRECTION.Column);
  assert.equal(FormaTS.AdaptiveShell({ name: "Shell", compact: true, direction: "row" }).props.direction, "row");
});

test("grid builder and Modifier.grid encode OP_GRID and reject invalid tracks", () => {
  const batches = [];
  attachWebHost({
    submit_fuic(bytes) {
      batches.push(bytes.slice().buffer);
      return 0;
    },
  });

  const vnode = FormaTS.grid(
    {
      columns: [{ kind: "Px", value: 120 }, "1fr", "auto", "25%", "min-content", "max-content"],
      rows: [{ kind: "Px", value: 48 }],
      autoFlow: "RowDense",
      gap: 8,
    },
    text("Cell A"),
    text("Cell B"),
  );
  mount(vnode);
  assert.equal(batches.length, 1);
  const nodes = decodeFuicModifierOps(batches[0]);
  const gridOp = nodes[0].ops.find((o) => o.tag === IR.MODIFIER_OP.Grid);
  assert.ok(gridOp, "expected OP_GRID in FUIC v2 batch");
  assert.equal(gridOp.autoFlow, IR.GRID_AUTO_FLOW.RowDense);
  assert.equal(gridOp.columns.length, 6);
  assert.equal(gridOp.rows.length, 1);
  assert.equal(gridOp.columns[0].kind, 0);
  assert.equal(gridOp.columns[0].value, 120);
  assert.equal(gridOp.columns[1].kind, 2);
  assert.equal(gridOp.columns[1].value, 1);

  batches.length = 0;
  const modNode = column(
    { modifier: FormaTS.Modifier.new().grid({ columns: ["1fr", "2fr"], autoFlow: "Column" }) },
    text("X"),
  );
  mount(modNode);
  const modGrid = decodeFuicModifierOps(batches[0])[0].ops.find((o) => o.tag === IR.MODIFIER_OP.Grid);
  assert.ok(modGrid);
  assert.equal(modGrid.autoFlow, IR.GRID_AUTO_FLOW.Column);
  assert.equal(modGrid.columns.length, 2);

  assert.throws(
    () => mount(FormaTS.grid({ columns: Array.from({ length: 65 }, () => "1fr") })),
    RangeError,
  );
  assert.throws(
    () => mount(FormaTS.grid({ columns: [{ kind: "Px", value: -1 }] })),
    RangeError,
  );
});

function findVNode(root, pred) {
  if (!root || typeof root !== "object") return null;
  if (pred(root)) return root;
  const kids = Array.isArray(root.children) ? root.children : [];
  for (const child of kids) {
    const found = findVNode(child, pred);
    if (found) return found;
  }
  return null;
}

function collectVNodes(root, pred, out = []) {
  if (!root || typeof root !== "object") return out;
  if (pred(root)) out.push(root);
  const kids = Array.isArray(root.children) ? root.children : [];
  for (const child of kids) collectVNodes(child, pred, out);
  return out;
}

test("data_table_supports_sort_selection_sticky_virtual_window_and_events", () => {
  const batches = [];
  let pendingEvents = [];
  attachWebHost({
    submit_fuic(bytes) {
      batches.push(bytes.slice().buffer);
      return 0;
    },
    drain_events() {
      const out = pendingEvents.length ? encodeFuevFrame(pendingEvents) : new ArrayBuffer(0);
      pendingEvents = [];
      return out;
    },
  });

  const sorted = [];
  const clicked = [];
  const toggled = [];
  const rows = Array.from({ length: 50 }, (_, i) => [`User ${i}`, String(i)]);
  const table = FormaTS.DataTable({
    name: "Users",
    columns: ["Name", "Age"],
    rows,
    compact: true,
    sortCol: [0, true],
    selectedRows: new Set([1]),
    stickyHeader: true,
    viewportHeight: 84,
    scrollOffset: 280,
    overscan: 0,
    onSort: (ci) => sorted.push(ci),
    onRowClick: (ri) => clicked.push(ri),
    onRowSelect: (ri) => toggled.push(ri),
  });

  assert.equal(table.props.role, "Grid");
  assert.ok((table.props.axStates & IR.AX_STATE.MULTISELECTABLE) !== 0);
  assert.equal(table.props.border.width, 1);
  assert.ok(findVNode(table, (n) => n.props && n.props.key === "__spacer_top"));
  assert.ok(findVNode(table, (n) => n.props && n.props.key === "__spacer_bottom"));
  assert.ok(findVNode(table, (n) => n.props && n.props.name === "Name ↑"));
  const hdr = findVNode(table, (n) => n.props && n.props.key === "header");
  assert.equal(hdr.props.surface, "elevated");

  // Trigger wired sort callback via FUEV v2 Callback event and verify Scroll stays on dt-rows only.
  mount(table);
  const nodes = decodeFuicModifierOps(batches[0]);
  const outerGrid = nodes.find((n) => n.ops.some((o) => o.tag === IR.MODIFIER_OP.AxRole && o.value === IR.ROLE.Grid));
  assert.ok(outerGrid);
  assert.equal(outerGrid.ops.some((o) => o.tag === IR.MODIFIER_OP.Scroll), false, "DataTable outer Grid must not carry Scroll op");
  const dtScrollNodes = nodes.filter((n) => n.ops.some((o) => o.tag === IR.MODIFIER_OP.Scroll));
  assert.equal(dtScrollNodes.length, 1, "DataTable must emit exactly one Scroll op on inner rows container");
  assert.equal(dtScrollNodes[0].key, "dt-rows");
  assert.equal(dtScrollNodes[0].ops.find((o) => o.tag === IR.MODIFIER_OP.Scroll).offset, 280);
  const sortNode = nodes.find((n) => n.ops.some((o) => o.tag === IR.MODIFIER_OP.AxName && o.value === "Name ↑"));
  const sortBind = sortNode.ops.find((o) => o.tag === IR.MODIFIER_OP.BindCallback);
  assert.ok(sortBind);
  pendingEvents = [{ tag: "Callback", callback: sortBind.id, node: sortNode.id }];
  assert.equal(dispatchEvents(), 1);
  assert.deepEqual(sorted, [0]);

  // Empty state and direct row click/select callbacks.
  const empty = FormaTS.DataTable({ name: "Empty", columns: ["Name"], rows: [] });
  assert.ok(findVNode(empty, (n) => n.props && n.props.text === "No rows"));
  const small = FormaTS.DataTable({
    name: "Small",
    columns: ["Name"],
    rows: [["Ada"], ["Grace"]],
    selectedRows: [1],
    onRowClick: (ri) => clicked.push(ri),
    onRowSelect: (ri) => toggled.push(ri),
  });
  const selRow = findVNode(small, (n) => n.props && n.props.key === "r-1");
  assert.equal(selRow.props.role, "ListItem");
  assert.equal(selRow.props.selected, true);
  selRow.props.onTrigger();
  findVNode(small, (n) => n.props && n.props.key === "sel-1").props.onTrigger();
  assert.deepEqual(clicked, [1]);
  assert.deepEqual(toggled, [1]);

  // Negative & past-end scroll clamping produce valid spacers.
  const clamped = FormaTS.DataTable({ name: "Clamp", columns: ["A"], rows, viewportHeight: 100, scrollOffset: -50, overscan: 0 });
  assert.equal(findVNode(clamped, (n) => n.props && n.props.key === "__spacer_top"), null);
  const pastEnd = FormaTS.DataTable({ name: "End", columns: ["A"], rows, viewportHeight: 100, scrollOffset: 99999, overscan: 0 });
  assert.equal(findVNode(pastEnd, (n) => n.props && n.props.key === "__spacer_bottom"), null);
});

test("date_picker_and_calendar_render_7col_grid_leap_year_range_and_pick", () => {
  const picked = [];
  const calDays = [];
  let prevCount = 0;
  let nextCount = 0;

  // Leap year checks: 2024=29, 2026=28, 1900=28, 2000=29.
  for (const [year, expectedDays] of [[2024, 29], [2026, 28], [1900, 28], [2000, 29]]) {
    const dp = FormaTS.DatePicker({ name: `DP-${year}`, year, month: 2 });
    assert.equal(dp.props.role, "Grid");
    const dayButtons = collectVNodes(dp, (n) => n.props && n.props.role === "Button" && /^\d{8}$/.test(String(n.props.key)));
    assert.equal(dayButtons.length, expectedDays, `year ${year} Feb day count`);
  }

  // Month clamping + reversed start > end normalization + range selection + onPick.
  const rangeDp = FormaTS.DatePicker({
    name: "RangeDP",
    year: 2026,
    month: 13,
    start: 20261215,
    end: 20261210,
    onPick: (ymd) => picked.push(ymd),
  });
  const d10 = findVNode(rangeDp, (n) => n.props && n.props.key === "20261210");
  const d12 = findVNode(rangeDp, (n) => n.props && n.props.key === "20261212");
  const d15 = findVNode(rangeDp, (n) => n.props && n.props.key === "20261215");
  assert.equal(d10.props.selected, true);
  assert.equal(d12.props.selected, true);
  assert.equal(d15.props.selected, true);
  assert.equal(d10.props.background, "Accent");
  assert.equal(d12.props.background, "Info");
  d12.props.onTrigger();
  assert.deepEqual(picked, [20261212]);

  const cal = FormaTS.CalendarView({
    name: "Cal",
    year: 2026,
    month: 0,
    selectedDay: 5,
    events: [{ day: 5, title: "Launch", tone: "Danger" }, { day: 5, title: "Sync", tone: "Success" }],
    onSelectDay: (d) => calDays.push(d),
    onPrevMonth: () => { prevCount += 1; },
    onNextMonth: () => { nextCount += 1; },
  });
  assert.equal(cal.props.role, "Grid");
  assert.ok(findVNode(cal, (n) => n.props && n.props.key === "day-5" && n.props.selected === true));
  findVNode(cal, (n) => n.props && n.props.key === "cal-prev").props.onTrigger();
  findVNode(cal, (n) => n.props && n.props.key === "cal-next").props.onTrigger();
  findVNode(cal, (n) => n.props && n.props.key === "day-5").props.onTrigger();
  assert.equal(prevCount, 1);
  assert.equal(nextCount, 1);
  assert.deepEqual(calDays, [5]);
});

test("log_viewer_filters_level_query_windows_and_jumps_to_latest", () => {
  let jumped = 0;
  const entries = Array.from({ length: 40 }, (_, i) => ({
    id: `e-${i}`,
    timestamp: `12:00:${String(i).padStart(2, "0")}`,
    level: i % 5 === 0 ? "ERROR" : "INFO",
    source: "core",
    message: i % 2 === 0 ? `needle-${i}` : `other-${i}`,
  }));

  const viewer = FormaTS.LogViewer({
    name: "Logs",
    entries,
    minLevel: "WARN",
    query: "NEEDLE",
    viewportHeight: 48,
    rowHeight: 24,
    scrollOffset: 0,
    overscan: 0,
    stickyBottom: true,
    onJumpLatest: () => { jumped += 1; },
  });
  const list = findVNode(viewer, (n) => n.props && n.props.role === "List");
  assert.ok(list);
  assert.ok(findVNode(viewer, (n) => n.props && n.props.label === "PAUSED"));
  assert.equal(findVNode(list, (n) => n.props && n.props.key === "__spacer_bottom").props.height, 48);
  const jumpBtn = findVNode(viewer, (n) => n.props && n.props.name === "Jump to latest");
  jumpBtn.props.onTrigger();
  assert.equal(jumped, 1);

  const empty = FormaTS.LogViewer({ name: "EmptyLogs", entries, query: "no-such-match" });
  assert.ok(findVNode(empty, (n) => n.props && n.props.text === "No matching log lines"));

  const tail = FormaTS.LogViewer({ name: "Tail", entries: ["boot"], stickyBottom: true });
  assert.ok(findVNode(tail, (n) => n.props && n.props.label === "TAIL"));

  // Wire check: Scroll and Height stay strictly on lv-list (with clamped effectiveOffset), never outer wrapper.
  const batches = [];
  attachWebHost({
    submit_fuic(bytes) {
      batches.push(bytes.slice().buffer);
      return 0;
    },
  });
  mount(FormaTS.LogViewer({
    name: "Logs",
    entries,
    minLevel: "WARN",
    query: "NEEDLE",
    viewportHeight: 48,
    height: 48,
    rowHeight: 24,
    scrollOffset: 99999,
    scrollAxis: "Vertical",
    overscan: 0,
    stickyBottom: false,
  }));
  const lvNodes = decodeFuicModifierOps(batches[0]);
  const lvOuter = lvNodes[0];
  assert.equal(lvOuter.ops.some((o) => o.tag === IR.MODIFIER_OP.Scroll), false, "LogViewer outer wrapper must not carry Scroll op");
  assert.equal(lvOuter.ops.some((o) => o.tag === IR.MODIFIER_OP.Height), false, "LogViewer outer wrapper must not carry Height op");
  const lvScrollNodes = lvNodes.filter((n) => n.ops.some((o) => o.tag === IR.MODIFIER_OP.Scroll));
  assert.equal(lvScrollNodes.length, 1, "LogViewer must emit exactly one Scroll op on lv-list");
  assert.equal(lvScrollNodes[0].key, "lv-list");
  assert.equal(lvScrollNodes[0].ops.find((o) => o.tag === IR.MODIFIER_OP.Scroll).offset, 48);
});

test("input_progress_slider_and_range_widgets_render_tracks_and_clamp_events", () => {
  const batches = [];
  let pendingEvents = [];
  attachWebHost({
    submit_fuic(bytes) {
      batches.push(bytes.slice().buffer);
      return 0;
    },
    drain_events() {
      const out = pendingEvents.length ? encodeFuevFrame(pendingEvents) : new ArrayBuffer(0);
      pendingEvents = [];
      return out;
    },
  });

  // ProgressBar NaN guard + fill width.
  const nanPb = FormaTS.ProgressBar({ name: "Sync", ratio: Number.NaN, width: 200 });
  assert.equal(findVNode(nanPb, (n) => n.props && n.props.key === "fill").props.width, 0);
  const halfPb = FormaTS.ProgressBar({ name: "Sync", ratio: 0.5, width: 200, showLabel: true });
  assert.equal(findVNode(halfPb, (n) => n.props && n.props.key === "fill").props.width, 100);

  // NumberInput string value + invalid value + precision clamp (0..=20) + steppers.
  const numChanges = [];
  const strNum = FormaTS.NumberInput({
    name: "Qty",
    value: "1",
    min: 0,
    max: 3,
    step: 0.5,
    precision: 99,
    prefix: "$",
    suffix: "x",
    onChange: (v) => numChanges.push(v),
  });
  const readoutInput = findVNode(strNum, (n) => n.kind === "input");
  assert.ok(readoutInput.props.value.startsWith("$1."));
  assert.ok(readoutInput.props.value.endsWith("x"));
  findVNode(strNum, (n) => n.props && n.props.name === "Increase").props.onTrigger();
  findVNode(strNum, (n) => n.props && n.props.name === "Decrease").props.onTrigger();
  assert.deepEqual(numChanges, [1.5, 0.5]);
  // Invalid string value does not throw TypeError/RangeError.
  const badNum = FormaTS.NumberInput({ name: "Bad", value: "abc", precision: -5 });
  assert.equal(findVNode(badNum, (n) => n.kind === "input").props.value, "abc");

  // OtpInput digits clamping + FocusRing + CALLBACK_EVENT.Input wire binding.
  const otpChanges = [];
  const otp = FormaTS.OtpInput({ name: "OTP", value: "12", digits: 99, onChange: (ev) => otpChanges.push(ev.tag) });
  const otpCells = collectVNodes(otp, (n) => n.props && String(n.props.key).startsWith("otp-"));
  assert.equal(otpCells.length, 12);
  assert.equal(otpCells[2].props.border.color, "FocusRing");
  batches.length = 0;
  mount(otp);
  const otpNodes = decodeFuicModifierOps(batches[0]);
  const otpInputBind = otpNodes[0].ops.find((o) => o.tag === IR.MODIFIER_OP.BindCallback && o.event === IR.CALLBACK_EVENT.Input);
  assert.ok(otpInputBind, "OtpInput must bind CALLBACK_EVENT.Input for onChange");
  pendingEvents = [{ tag: "Callback", callback: otpInputBind.id, node: otpNodes[0].id }];
  assert.equal(dispatchEvents(), 1);
  assert.deepEqual(otpChanges, ["Callback"]);

  // RichEditor aligns with primitives.rs (Text child multiline=true) + default height 96 + Input binding.
  const edChanges = [];
  const ed = FormaTS.RichEditor({ name: "Bio", value: "Line1\nLine2", onChange: (ev) => edChanges.push(ev.tag) });
  assert.equal(ed.props.role, "TextInput");
  assert.equal(ed.props.height, 96);
  assert.equal(ed.props.clip, true);
  batches.length = 0;
  mount(ed);
  const edNodes = decodeFuicModifierOps(batches[0]);
  const edBind = edNodes[0].ops.find((o) => o.tag === IR.MODIFIER_OP.BindCallback && o.event === IR.CALLBACK_EVENT.Input);
  assert.ok(edBind, "RichEditor must bind CALLBACK_EVENT.Input for onChange");
  const edText = edNodes.find((n) => n.text && n.text.value === "Line1\nLine2");
  assert.ok(edText && edText.text.multiline === true, "RichEditor Text child must emit multiline=true");
  pendingEvents = [{ tag: "Callback", callback: edBind.id, node: edNodes[0].id }];
  assert.equal(dispatchEvents(), 1);
  assert.deepEqual(edChanges, ["Callback"]);

  // Slider + RangeSlider minGap + SeekBar durationSecs=0 guard.
  const sliderChanges = [];
  const sl = FormaTS.Slider({ name: "Vol", value: 90, min: 0, max: 100, step: 20, onChange: (v) => sliderChanges.push(v) });
  findVNode(sl, (n) => n.props && n.props.name === "Increase").props.onTrigger();
  assert.deepEqual(sliderChanges, [100]);

  const rsChanges = [];
  const rs = FormaTS.RangeSlider({ name: "Price", low: 40, high: 45, min: 0, max: 100, step: 10, minGap: 20, onChange: (v) => rsChanges.push(v) });
  const loInc = findVNode(rs, (n) => n.props && n.props.name === "Increase low");
  assert.equal(loInc.props.disabled, true);
  findVNode(rs, (n) => n.props && n.props.name === "Increase high").props.onTrigger();
  assert.deepEqual(rsChanges, [[40, 70]]);

  const sbChanges = [];
  const sb = FormaTS.SeekBar({ name: "Seek", currentSecs: 5, bufferedSecs: 20, durationSecs: 0, chapters: [0.5], onChange: (v) => sbChanges.push(v) });
  assert.ok(findVNode(sb, (n) => n.props && n.props.key === "ch-0"));
  assert.ok(findVNode(sb, (n) => n.props && n.props.text === "00:01"));

  // Toggle 36x20 track + circular thumb, ShortcutRecorder states.
  const tg = FormaTS.Toggle({ label: "Dark", checked: true });
  const track = findVNode(tg, (n) => n.props && n.props.key === "track");
  assert.equal(track.props.width, 36);
  assert.equal(track.props.height, 20);
  assert.equal(track.children[0].props.width, 16);

  // Wire check: Slider / RangeSlider / SeekBar bind Drag strictly once on inner Slider track
  // and strip width/height from outer Generic wrappers.
  for (const [label, build] of [
    ["Slider", () => FormaTS.Slider({ name: "Vol", value: 50, width: 160, height: 24, onChange: () => {}, onDrag: () => {}, onTrigger: () => {} })],
    ["RangeSlider", () => FormaTS.RangeSlider({ name: "Price", low: 20, high: 80, width: 180, height: 12, onChange: () => {}, onDrag: () => {} })],
    ["SeekBar", () => FormaTS.SeekBar({ name: "Seek", currentSecs: 10, durationSecs: 60, width: 280, height: 20, onChange: () => {}, onDrag: () => {} })],
  ]) {
    batches.length = 0;
    mount(build());
    const wNodes = decodeFuicModifierOps(batches[0]);
    const outer = wNodes[0];
    assert.equal(outer.ops.some((o) => o.tag === IR.MODIFIER_OP.Drag), false, `${label}: outer wrapper must not carry Drag op`);
    assert.equal(outer.ops.some((o) => o.tag === IR.MODIFIER_OP.Width), false, `${label}: outer wrapper must not carry Width op`);
    assert.equal(outer.ops.some((o) => o.tag === IR.MODIFIER_OP.Height), false, `${label}: outer wrapper must not carry Height op`);
    const dragNodes = wNodes.filter((n) => n.ops.some((o) => o.tag === IR.MODIFIER_OP.Drag));
    assert.equal(dragNodes.length, 1, `${label}: expected exactly one Drag op on inner Slider track`);
    assert.ok(
      dragNodes[0].ops.some((o) => o.tag === IR.MODIFIER_OP.AxRole && o.value === IR.ROLE.Slider),
      `${label}: Drag op must reside on Role::Slider node`,
    );
    if (label === "Slider") {
      assert.equal(outer.ops.some((o) => o.tag === IR.MODIFIER_OP.BindCallback), false, "Slider outer wrapper must not bind onTrigger");
      assert.equal(
        dragNodes[0].ops.filter((o) => o.tag === IR.MODIFIER_OP.BindCallback).length,
        1,
        "Slider track must bind onTrigger exactly once",
      );
    }
  }

  let toggledRec = 0;
  let clearedRec = 0;
  const srRec = FormaTS.ShortcutRecorder({ name: "Save", recording: true, onToggle: () => { toggledRec += 1; }, onClear: () => { clearedRec += 1; } });
  assert.ok(findVNode(srRec, (n) => n.props && n.props.label === "Press keys…"));
  findVNode(srRec, (n) => n.props && n.props.key === "toggle").props.onTrigger();
  findVNode(srRec, (n) => n.props && n.props.key === "clear").props.onTrigger();
  assert.equal(toggledRec, 1);
  assert.equal(clearedRec, 1);
  const srEmpty = FormaTS.ShortcutRecorder({ name: "Save", combo: "" });
  assert.ok(findVNode(srEmpty, (n) => n.props && n.props.label === "Unbound"));
});

test("layout_nav_and_tree_widgets_cover_structure_recursion_and_guards", () => {
  const batches = [];
  attachWebHost({
    submit_fuic(bytes) {
      batches.push(bytes.slice().buffer);
      return 0;
    },
  });

  // TreeView recursion + cycle guard + string selected NOT leaking onto Tree container.
  const cyclic = { id: "root", label: "Root", children: [] };
  cyclic.children.push(cyclic);
  const treeSel = [];
  const treeTog = [];
  const tv = FormaTS.TreeView({
    name: "Files",
    roots: [
      { id: "src", label: "src", children: [{ id: "main", label: "main.rs" }] },
      cyclic,
    ],
    expanded: ["src", "root"],
    selected: "main",
    onSelect: (id) => treeSel.push(id),
    onToggle: (id) => treeTog.push(id),
  });
  mount(tv);
  const tvNodes = decodeFuicModifierOps(batches[0]);
  const treeRoot = tvNodes.find((n) => n.ops.some((o) => o.tag === IR.MODIFIER_OP.AxRole && o.value === IR.ROLE.Tree));
  const rootAx = treeRoot.ops.find((o) => o.tag === IR.MODIFIER_OP.AxStates);
  assert.equal(rootAx ? (rootAx.set & IR.AX_STATE.SELECTED) : 0, 0, "TreeView must not leak string selected onto Tree root");
  assert.ok(findVNode(tv, (n) => n.props && n.props.name === "main.rs"));
  findVNode(tv, (n) => n.props && n.props.name === "Toggle src").props.onTrigger();
  findVNode(tv, (n) => n.props && n.props.key === "lbl-main").props.onTrigger();
  assert.deepEqual(treeTog, ["src"]);
  assert.deepEqual(treeSel, ["main"]);

  // SplitPane sash + ratio clamp + vertical/horizontal.
  const spVert = FormaTS.SplitPane({ name: "S", orientation: "vertical", ratio: 5, leading: text("L"), trailing: text("R"), onDrag: () => {} });
  assert.equal(spVert.props.direction, "column");
  assert.equal(findVNode(spVert, (n) => n.props && n.props.key === "leading").props.flexGrow, 0.9);
  assert.ok(findVNode(spVert, (n) => n.props && n.props.name === "Resize S"));

  // Carousel empty / single / multi + clamp.
  assert.ok(findVNode(FormaTS.Carousel({ name: "Empty", items: [] }), (n) => n.props && n.props.text === "No slides"));
  assert.equal(findVNode(FormaTS.Carousel({ name: "One", items: ["Only"] }), (n) => n.props && n.props.key === "carousel-controls"), null);
  const carSel = [];
  const multi = FormaTS.Carousel({ name: "Slides", items: ["A", "B", "C"], active: 99, onSelect: (i) => carSel.push(i) });
  findVNode(multi, (n) => n.props && n.props.key === "next").props.onTrigger();
  assert.deepEqual(carSel, [0]);

  // AdaptiveShell navItems (Sidebar Navigation + Detail vs Rail TabList) + flexWrap wire op.
  const sidebar = FormaTS.AdaptiveShell({
    name: "Shell",
    widthDp: 1024,
    navItems: ["Home", "Logs"],
    active: 1,
    header: text("Top"),
    detailPane: text("Inspector"),
    onSelect: () => {},
  }, text("Body"));
  assert.ok(findVNode(sidebar, (n) => n.props && n.props.role === "Navigation"));
  assert.ok(findVNode(sidebar, (n) => n.props && n.props.name === "Detail"));
  const rail = FormaTS.AdaptiveShell({ name: "Shell", widthDp: 700, navItems: ["Home", "Logs"], active: 0 });
  assert.ok(findVNode(rail, (n) => n.props && n.props.role === "TabList"));

  // CodeView gutter/scroll/active/diagnostics.
  const cv = FormaTS.CodeView({
    name: "Src",
    code: "l1\nl2\nl3",
    lineNumbers: true,
    scrollLine: 1,
    viewportLines: 2,
    activeLine: 2,
    lineDiagnostics: [[2, "Warning"], [2, "Danger"]],
  });
  assert.equal(findVNode(cv, (n) => n.props && n.props.key === "line-1"), null);
  assert.equal(findVNode(cv, (n) => n.props && n.props.key === "diag-2").props.background, "Danger");

  // ContainerQueryBox size classes + builder.
  const cqb = FormaTS.ContainerQueryBox({ name: "CQB", width: 900 }, (sc, w) => text(`${sc}:${w}`));
  assert.equal(findVNode(cqb, (n) => n.kind === "text").props.text, "expanded:900");
  assert.equal(FormaTS.ContainerQueryBox({ name: "CQB", width: Number.NaN }).props.sizeClass, "compact");

  // ResponsiveGrid chunking + spacer padding + columns=0 clamp.
  const rg = FormaTS.ResponsiveGrid({ name: "RG", columns: 3, gap: 6 }, text("1"), text("2"), text("3"), text("4"));
  assert.equal(rg.children.length, 2);
  assert.equal(rg.children[1].children.length, 3);
  assert.equal(FormaTS.ResponsiveGrid({ name: "RG0", columns: 0 }, text("A")).children.length, 1);

  // PullToRefresh banner + BUSY + onRefresh + flexWrap wire op check.
  let refreshed = 0;
  const ptr = FormaTS.PullToRefresh({ name: "Feed", pullRatio: 1, onRefresh: () => { refreshed += 1; } }, text("Body"));
  assert.ok(findVNode(ptr, (n) => n.props && n.props.role === "Status" && n.props.name === "Release to refresh"));
  findVNode(ptr, (n) => n.props && n.props.name === "Refresh").props.onTrigger();
  assert.equal(refreshed, 1);
  const ptrBusy = FormaTS.PullToRefresh({ name: "Feed", refreshing: true });
  assert.ok((ptrBusy.props.axStates & IR.AX_STATE.BUSY) !== 0);

  batches.length = 0;
  mount(column({ flexWrap: true }, text("Wrapped")));
  const flexOp = decodeFuicModifierOps(batches[0])[0].ops.find((o) => o.tag === IR.MODIFIER_OP.Flex);
  assert.equal(flexOp.wrap, true);
});

test("datatable_and_logviewer_emit_variable_row_heights_clamp_invalid_and_cache_index", () => {
  assert.equal(typeof FormaTS.createVirtualHeightIndex, "function");

  // Exact per-row variable heights in DataTable and LogViewer.
  const rowHeights = [24, 48, 36];
  const dt = FormaTS.DataTable({
    name: "VarTable",
    columns: ["Item"],
    rows: [["A"], ["B"], ["C"]],
    viewportHeight: 160,
    rowHeights,
    overscan: 0,
  });
  assert.deepEqual(
    [0, 1, 2].map((i) => findVNode(dt, (n) => n.props && n.props.key === `r-${i}`).props.height),
    [24, 48, 36]
  );

  const lvEntries = [
    { id: "log-0", level: "INFO", message: "first" },
    { id: "log-1", level: "WARN", message: "second" },
    { id: "log-2", level: "ERROR", message: "third" },
  ];
  const lv = FormaTS.LogViewer({
    name: "VarLogs",
    entries: lvEntries,
    viewportHeight: 160,
    rowHeight: 24,
    rowHeights,
    stickyBottom: false,
    scrollOffset: 0,
    overscan: 0,
  });
  assert.deepEqual(
    [0, 1, 2].map((i) => findVNode(lv, (n) => n.props && n.props.key === `log-${i}`).props.height),
    [24, 48, 36]
  );

  // Filtered LogViewer preserves original entry heights (rows 1 and 2 -> 48, 36).
  const lvFiltered = FormaTS.LogViewer({
    name: "FilteredVarLogs",
    entries: lvEntries,
    minLevel: "WARN",
    viewportHeight: 160,
    rowHeight: 24,
    rowHeights,
    stickyBottom: false,
    scrollOffset: 0,
    overscan: 0,
  });
  assert.equal(findVNode(lvFiltered, (n) => n.props && n.props.key === "log-0"), null);
  assert.deepEqual(
    [1, 2].map((i) => findVNode(lvFiltered, (n) => n.props && n.props.key === `log-${i}`).props.height),
    [48, 36]
  );

  // Review Focus #2: 0, NaN, negative, and Infinity heights + scroll beyond total height clamp safely.
  const badHeights = [24, 0, -12, Number.NaN, Number.POSITIVE_INFINITY, Number.NEGATIVE_INFINITY, 36];
  const badRows = badHeights.map((_, i) => [`Row ${i}`]);
  const badEntries = badHeights.map((_, i) => ({ id: `b-${i}`, level: "INFO", message: `m-${i}` }));
  for (const scrollOffset of [-50, 0, 120, 999999, Number.NaN, Number.POSITIVE_INFINITY]) {
    const dtBad = FormaTS.DataTable({
      name: "BadDT",
      columns: ["Name"],
      rows: badRows,
      rowHeight: 30,
      rowHeights: badHeights,
      viewportHeight: 90,
      scrollOffset,
      overscan: 0,
    });
    const spacersAndRows = collectVNodes(
      dtBad,
      (n) => n.props && (/^r-\d+$/.test(String(n.props.key)) || String(n.props.key).startsWith("__spacer_"))
    );
    assert.ok(spacersAndRows.length > 0);
    for (const node of spacersAndRows) {
      assert.ok(Number.isFinite(node.props.height) && node.props.height >= 0, `bad DT height on ${node.props.key}: ${node.props.height}`);
    }

    const lvBad = FormaTS.LogViewer({
      name: "BadLV",
      entries: badEntries,
      rowHeight: 20,
      rowHeights: badHeights,
      viewportHeight: 60,
      scrollOffset,
      stickyBottom: false,
      overscan: 0,
    });
    const lvNodes = collectVNodes(
      lvBad,
      (n) => n.props && (/^b-\d+$/.test(String(n.props.key)) || String(n.props.key).startsWith("__spacer_"))
    );
    assert.ok(lvNodes.length > 0);
    for (const node of lvNodes) {
      assert.ok(Number.isFinite(node.props.height) && node.props.height >= 0, `bad LV height on ${node.props.key}: ${node.props.height}`);
    }
  }

  // Standalone createVirtualHeightIndex caches prefix sums across scroll ticks and supports O(log N) update.
  const manyHeights = Array.from({ length: 200 }, (_, i) => (i % 3 === 0 ? 24 : i % 3 === 1 ? 48 : 36));
  const manyRows = manyHeights.map((_, i) => [`R${i}`]);
  const index = FormaTS.createVirtualHeightIndex(manyHeights, 36);
  assert.equal(index.buildCount, 1);
  assert.equal(index.offsetOf(0), 0);
  assert.equal(index.offsetOf(3), 24 + 48 + 36);
  assert.equal(index.findOffset(24, 200), 1);
  assert.equal(index.findOffset(72, 200), 2);
  for (let tick = 0; tick < 20; tick += 1) {
    const view = FormaTS.DataTable({
      name: "CachedDT",
      columns: ["K"],
      rows: manyRows,
      rowHeight: 36,
      rowHeights: index,
      viewportHeight: 120,
      scrollOffset: tick * 90,
      overscan: 1,
    });
    assert.ok(findVNode(view, (n) => n.props && n.props.key === "dt-rows"));
  }
  assert.equal(index.buildCount, 1, "scroll ticks must reuse cached Fenwick/prefix index without O(N) rebuild");

  // Point update mutates Fenwick tree in O(log N) without rebuilding, and DataTable reflects new height.
  const prevTotal = index.totalHeight();
  index.update(1, 80);
  assert.equal(index.buildCount, 1);
  assert.equal(index.heightAt(1), 80);
  assert.equal(index.totalHeight(), prevTotal + 32);
  const updatedDt = FormaTS.DataTable({
    name: "UpdatedDT",
    columns: ["K"],
    rows: manyRows,
    rowHeight: 36,
    rowHeights: index,
    viewportHeight: 120,
    scrollOffset: 0,
    overscan: 0,
  });
  assert.equal(findVNode(updatedDt, (n) => n.props && n.props.key === "r-1").props.height, 80);

  // Zero-default standalone index handles 0/NaN/negative safely without infinite loops or NaN.
  const zeroIdx = FormaTS.createVirtualHeightIndex([0, Number.NaN, -5]);
  assert.equal(zeroIdx.totalHeight(), 0);
  assert.equal(zeroIdx.findOffset(10, 3), 2);
  assert.equal(zeroIdx.findOffsetStrict(10, 3), 2);

  // Important 2: Filtered LogViewer reuses cached Fenwick index across scroll ticks and preserves 0 heights.
  const zeroFilterIdx = FormaTS.createVirtualHeightIndex([24, 0, 36]);
  const filterEntries = [
    { id: "log-0", level: "INFO", message: "skip" },
    { id: "log-1", level: "WARN", message: "zero-height" },
    { id: "log-2", level: "ERROR", message: "tall" },
  ];
  const lvZeroFirst = FormaTS.LogViewer({
    name: "ZeroFilteredLogs",
    entries: filterEntries,
    minLevel: "WARN",
    viewportHeight: 160,
    rowHeight: 24,
    rowHeights: zeroFilterIdx,
    stickyBottom: false,
    scrollOffset: 0,
    overscan: 0,
  });
  assert.deepEqual(
    [1, 2].map((i) => findVNode(lvZeroFirst, (n) => n.props && n.props.key === `log-${i}`).props.height),
    [0, 36]
  );
  assert.equal(typeof FormaTS._filteredHeightBuildCount, "function");
  const filteredBuildsAfterFirst = FormaTS._filteredHeightBuildCount();
  for (let tick = 1; tick <= 20; tick += 1) {
    FormaTS.LogViewer({
      name: "ZeroFilteredLogs",
      entries: filterEntries,
      minLevel: "WARN",
      viewportHeight: 20,
      rowHeight: 24,
      rowHeights: zeroFilterIdx,
      stickyBottom: false,
      scrollOffset: tick * 4,
      overscan: 0,
    });
  }
  assert.equal(
    FormaTS._filteredHeightBuildCount(),
    filteredBuildsAfterFirst,
    "filtered LogViewer must reuse cached Fenwick index across scroll ticks"
  );
  assert.equal(zeroFilterIdx.buildCount, 1);

  // In-place mutation keeping entries.length and filtered.length identical must invalidate cache.
  filterEntries[0].level = "WARN";
  filterEntries[1].level = "INFO";
  const lvMutated = FormaTS.LogViewer({
    name: "ZeroFilteredLogs",
    entries: filterEntries,
    minLevel: "WARN",
    viewportHeight: 160,
    rowHeight: 24,
    rowHeights: zeroFilterIdx,
    stickyBottom: false,
    scrollOffset: 0,
    overscan: 0,
  });
  assert.deepEqual(
    [0, 2].map((i) => findVNode(lvMutated, (n) => n.props && n.props.key === `log-${i}`).props.height),
    [24, 36]
  );
  const buildsAfterMutation = FormaTS._filteredHeightBuildCount();
  assert.equal(buildsAfterMutation, filteredBuildsAfterFirst + 1);
  // Repeating without mutation reuses the newly cached filtered index.
  FormaTS.LogViewer({
    name: "ZeroFilteredLogs",
    entries: filterEntries,
    minLevel: "WARN",
    viewportHeight: 20,
    rowHeight: 24,
    rowHeights: zeroFilterIdx,
    stickyBottom: false,
    scrollOffset: 8,
    overscan: 0,
  });
  assert.equal(FormaTS._filteredHeightBuildCount(), buildsAfterMutation);

  // sourceHeightIndex.update() increments version and invalidates filtered cache.
  zeroFilterIdx.update(0, 52);
  const lvAfterUpdate = FormaTS.LogViewer({
    name: "ZeroFilteredLogs",
    entries: filterEntries,
    minLevel: "WARN",
    viewportHeight: 160,
    rowHeight: 24,
    rowHeights: zeroFilterIdx,
    stickyBottom: false,
    scrollOffset: 0,
    overscan: 0,
  });
  assert.deepEqual(
    [0, 2].map((i) => findVNode(lvAfterUpdate, (n) => n.props && n.props.key === `log-${i}`).props.height),
    [52, 36]
  );
  assert.equal(FormaTS._filteredHeightBuildCount(), buildsAfterMutation + 1);

  // Important 3: rebuild() with no arguments preserves existing values/length/totalHeight.
  const rebuildIdx = FormaTS.createVirtualHeightIndex([24, 48, 36], 30);
  const rebuildTotalBefore = rebuildIdx.totalHeight();
  const rebuildCountBefore = rebuildIdx.buildCount;
  rebuildIdx.rebuild();
  assert.equal(rebuildIdx.length, 3);
  assert.equal(rebuildIdx.totalHeight(), rebuildTotalBefore);
  assert.equal(rebuildIdx.buildCount, rebuildCountBefore + 1);
  assert.equal(rebuildIdx.offsetOf(2), 72);
});
