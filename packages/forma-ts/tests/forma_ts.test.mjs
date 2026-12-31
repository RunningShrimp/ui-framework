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
      case IR.MODIFIER_OP.Flex:
        opt(() => { pos += 4; }); opt(() => { pos += 4; }); opt(skipSize); opt(() => { pos += 1; });
        return { tag };
      case IR.MODIFIER_OP.Align: opt(u8); opt(u8); opt(u8); return { tag };
      case IR.MODIFIER_OP.Scroll: u8(); opt(() => { pos += 4; }); return { tag };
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
      case IR.MODIFIER_OP.BindCallback: u8(); u32(); return { tag };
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
      u32(); str(); u16(); u8();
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
