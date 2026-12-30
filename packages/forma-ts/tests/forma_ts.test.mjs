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
