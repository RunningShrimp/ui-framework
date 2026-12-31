//! Browser Web Worker transport for `forma_runtime::WorkerComputePool` (`SPEC-V5-06-R1`).
//!
//! Uses `js_sys::Reflect` instead of adding extra `web-sys` Worker/MessageEvent features.
//! Note: `DEFAULT_WORKER_JS`'s `"panic_test"` op throws a JS `Error` to test browser
//! `onerror`/`messageerror` propagation — it does NOT execute Rust WASM panics inside a Worker.

use std::cell::RefCell;
use std::rc::Rc;

use forma_kernel::FormaError;
use forma_runtime::{
    JobId, JobStatus, TaskPriority, WebComputeCapabilities, WorkerComputePool, WorkerTaskRequest,
    WorkerTaskResponse, WorkerTransport, check_shared_memory_ready,
};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};

/// Static dedicated-worker script (`switch (msg.op)`, zero `eval`/`new Function`).
/// `"panic_test"` throws a JS `Error` to verify `onerror`/`messageerror` propagation.
const DEFAULT_WORKER_JS: &str = "self.onmessage=function(e){var m=e&&e.data;if(!m||typeof m.op!=='string')return;var b={id:m.id>>>0,epoch:m.epoch>>>0,generation:m.generation>>>0};if(m.op==='echo'){self.postMessage({id:b.id,epoch:b.epoch,generation:b.generation,kind:'completed',payload:m.payload||[]});}else if(m.op==='sum_u32'){var a=new Uint8Array(m.payload||[]),v=new DataView(a.buffer,a.byteOffset,a.byteLength),s=0;for(var i=0;i+4<=a.byteLength;i+=4)s=(s+v.getUint32(i,true))>>>0;var o=new Uint8Array(4);new DataView(o.buffer).setUint32(0,s,true);self.postMessage({id:b.id,epoch:b.epoch,generation:b.generation,kind:'completed',payload:Array.from(o)});}else if(m.op==='panic_test'){throw new Error('worker panic_test');}else if(m.op==='hang_test'){setTimeout(function(){},60000);}else{self.postMessage({id:b.id,epoch:b.epoch,generation:b.generation,kind:'failed',error:'unknown op'});}};";

#[inline]
fn jget(t: &JsValue, k: &str) -> Result<JsValue, JsValue> {
    js_sys::Reflect::get(t, &JsValue::from_str(k))
}
#[inline]
fn jset(t: &JsValue, k: &str, v: &JsValue) -> Result<(), JsValue> {
    let _ = js_sys::Reflect::set(t, &JsValue::from_str(k), v)?;
    Ok(())
}
#[inline]
fn jfn(t: &JsValue, k: &str) -> Result<js_sys::Function, JsValue> {
    jget(t, k)?
        .dyn_into::<js_sys::Function>()
        .map_err(|_| JsValue::from_str(k))
}
fn werr(reason: &str) -> FormaError {
    FormaError::CapabilityDenied {
        extension: String::from("compute-pool"),
        reason: reason.to_owned(),
    }
}
fn jserr(e: JsValue) -> FormaError {
    let s = e
        .as_string()
        .or_else(|| jget(&e, "message").ok().and_then(|m| m.as_string()))
        .unwrap_or_else(|| String::from("worker error"));
    werr(&s)
}

fn sync_clock() {
    let ms = web_sys::window()
        .and_then(|w| w.performance())
        .map(|p| p.now())
        .unwrap_or(0.0);
    if ms.is_finite() && ms >= 0.0 {
        let ns = ms * 1_000_000.0;
        forma_runtime::set_monotonic_clock_ns(if ns >= u64::MAX as f64 {
            u64::MAX
        } else {
            ns as u64
        });
    }
}

/// Probe `globalThis.Worker`, `SharedArrayBuffer`, and `crossOriginIsolated` without throwing.
#[must_use]
pub fn probe_web_compute_capabilities() -> WebComputeCapabilities {
    let g = js_sys::global();
    WebComputeCapabilities {
        worker_supported: jget(&g, "Worker").is_ok_and(|v| v.is_function()),
        shared_array_buffer: jget(&g, "SharedArrayBuffer").is_ok_and(|v| v.is_function()),
        cross_origin_isolated: jget(&g, "crossOriginIsolated")
            .ok()
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
    }
}

type WorkerListener = (JsValue, &'static str, Closure<dyn FnMut(JsValue)>);

struct ActiveMeta {
    id: JobId,
    epoch: u64,
    generation: u64,
}

struct WorkerSlot {
    worker: Option<JsValue>,
    active: Rc<RefCell<Option<ActiveMeta>>>,
    listeners: Vec<WorkerListener>,
}

impl WorkerSlot {
    fn terminate(&mut self) {
        for (target, event, closure) in self.listeners.drain(..) {
            if let Ok(f) = jfn(&target, "removeEventListener") {
                let _ = f.call2(
                    &target,
                    &JsValue::from_str(event),
                    closure.as_ref().unchecked_ref(),
                );
            }
        }
        if let Some(w) = self.worker.take()
            && let Ok(f) = jfn(&w, "terminate")
        {
            let _ = f.call0(&w);
        }
        if let Ok(mut meta) = self.active.try_borrow_mut() {
            *meta = None;
        }
    }
}

/// Dedicated Web Worker transport implementing [`WorkerTransport`].
pub struct BrowserWorkerTransport {
    caps: WebComputeCapabilities,
    script_url: String,
    owns_blob_url: bool,
    slots: Vec<WorkerSlot>,
    inbox: Rc<RefCell<Vec<WorkerTaskResponse>>>,
}

impl Drop for BrowserWorkerTransport {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl BrowserWorkerTransport {
    fn with_url(
        caps: WebComputeCapabilities,
        script_url: String,
        owns_blob_url: bool,
        count: usize,
    ) -> Self {
        let slots = (0..count.min(16))
            .map(|_| WorkerSlot {
                worker: None,
                active: Rc::new(RefCell::new(None)),
                listeners: Vec::new(),
            })
            .collect();
        Self {
            caps,
            script_url,
            owns_blob_url,
            slots,
            inbox: Rc::new(RefCell::new(Vec::new())),
        }
    }

    /// Construct a transport backed by the static Blob-URL [`DEFAULT_WORKER_JS`] script.
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] if `Worker` is unavailable, `worker_count == 0`,
    /// or Blob URL creation / CSP blocks worker execution.
    pub fn new_default(worker_count: usize) -> Result<Self, FormaError> {
        let caps = probe_web_compute_capabilities();
        if !caps.worker_supported {
            return Err(werr("worker-api-unavailable"));
        }
        if worker_count == 0 {
            return Err(werr("worker-spawn-unavailable"));
        }
        let url = (|| -> Result<String, JsValue> {
            let bag = web_sys::BlobPropertyBag::new();
            bag.set_type("text/javascript");
            let blob = web_sys::Blob::new_with_str_sequence_and_options(
                &js_sys::Array::of1(&JsValue::from_str(DEFAULT_WORKER_JS)),
                &bag,
            )?;
            let url_obj = jget(&js_sys::global(), "URL")?;
            jfn(&url_obj, "createObjectURL")?
                .call1(&url_obj, &blob)?
                .as_string()
                .ok_or_else(|| JsValue::from_str("blob url"))
        })()
        .map_err(jserr)?;
        Ok(Self::with_url(caps, url, true, worker_count))
    }

    /// Construct a transport pointing at a same-origin worker script (for strict CSP deployments).
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] if `Worker` is unavailable, `worker_count == 0`,
    /// or `script_url` is not same-origin `http:`/`https:`.
    pub fn new_with_script_url(script_url: &str, worker_count: usize) -> Result<Self, FormaError> {
        let caps = probe_web_compute_capabilities();
        if !caps.worker_supported {
            return Err(werr("worker-api-unavailable"));
        }
        if worker_count == 0 {
            return Err(werr("worker-spawn-unavailable"));
        }
        let resolved = (|| -> Result<String, JsValue> {
            let win = web_sys::window().ok_or_else(|| JsValue::from_str("no window"))?;
            let href = win.location().href()?;
            let origin = win.location().origin()?;
            let ctor = jfn(&js_sys::global(), "URL")?;
            let parsed = js_sys::Reflect::construct(
                &ctor,
                &js_sys::Array::of2(&JsValue::from_str(script_url), &JsValue::from_str(&href)),
            )?;
            let proto = jget(&parsed, "protocol")?.as_string().unwrap_or_default();
            let po = jget(&parsed, "origin")?.as_string().unwrap_or_default();
            if (proto != "http:" && proto != "https:") || po != origin {
                return Err(JsValue::from_str("cross-origin worker URL rejected"));
            }
            jget(&parsed, "href")?
                .as_string()
                .ok_or_else(|| JsValue::from_str("url"))
        })()
        .map_err(jserr)?;
        Ok(Self::with_url(caps, resolved, false, worker_count))
    }

    fn ensure_worker(&mut self, worker_idx: usize) -> Result<(), JsValue> {
        let slot = self
            .slots
            .get_mut(worker_idx)
            .ok_or_else(|| JsValue::from_str("bad slot"))?;
        if slot.worker.is_some() {
            return Ok(());
        }
        let ctor = jfn(&js_sys::global(), "Worker")?;
        let worker = js_sys::Reflect::construct(
            &ctor,
            &js_sys::Array::of1(&JsValue::from_str(&self.script_url)),
        )?;
        let add_fn = jfn(&worker, "addEventListener")?;

        let inbox_msg = Rc::clone(&self.inbox);
        let on_msg = Closure::wrap(Box::new(move |ev: JsValue| {
            let Ok(data) = jget(&ev, "data") else { return };
            let id = jget(&data, "id")
                .ok()
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0) as u64;
            let epoch = jget(&data, "epoch")
                .ok()
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0) as u64;
            let generation = jget(&data, "generation")
                .ok()
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0) as u64;
            let kind = jget(&data, "kind")
                .ok()
                .and_then(|v| v.as_string())
                .unwrap_or_default();
            let resp = match kind.as_str() {
                "completed" => {
                    let payload = jget(&data, "payload")
                        .ok()
                        .map(|v| {
                            if v.is_instance_of::<js_sys::Uint8Array>() {
                                js_sys::Uint8Array::new(&v).to_vec()
                            } else if js_sys::Array::is_array(&v) {
                                let arr = js_sys::Array::from(&v);
                                (0..arr.length())
                                    .map(|i| arr.get(i).as_f64().unwrap_or(0.0) as u8)
                                    .collect()
                            } else {
                                Vec::new()
                            }
                        })
                        .unwrap_or_default();
                    WorkerTaskResponse::Completed {
                        id: JobId(id),
                        epoch,
                        generation,
                        payload,
                    }
                }
                "failed" => WorkerTaskResponse::Failed {
                    id: JobId(id),
                    epoch,
                    generation,
                    error: FormaError::InvalidOperation {
                        reason: jget(&data, "error")
                            .ok()
                            .and_then(|v| v.as_string())
                            .unwrap_or_else(|| String::from("worker failed")),
                    },
                },
                _ => return,
            };
            if let Ok(mut q) = inbox_msg.try_borrow_mut() {
                q.push(resp);
            }
        }) as Box<dyn FnMut(JsValue)>);

        let push_fail = |inbox: Rc<RefCell<Vec<WorkerTaskResponse>>>,
                         active: Rc<RefCell<Option<ActiveMeta>>>,
                         fallback: &'static str| {
            Closure::wrap(Box::new(move |ev: JsValue| {
                if let Ok(f) = jfn(&ev, "preventDefault") {
                    let _ = f.call0(&ev);
                }
                let msg = jget(&ev, "message")
                    .ok()
                    .and_then(|v| v.as_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| String::from(fallback));
                if let Ok(meta) = active.try_borrow()
                    && let Some(a) = meta.as_ref()
                    && let Ok(mut q) = inbox.try_borrow_mut()
                {
                    q.push(WorkerTaskResponse::Failed {
                        id: a.id,
                        epoch: a.epoch,
                        generation: a.generation,
                        error: FormaError::InvalidOperation { reason: msg },
                    });
                }
            }) as Box<dyn FnMut(JsValue)>)
        };
        let on_err = push_fail(
            Rc::clone(&self.inbox),
            Rc::clone(&slot.active),
            "worker error",
        );
        let on_merr = push_fail(
            Rc::clone(&self.inbox),
            Rc::clone(&slot.active),
            "worker messageerror",
        );
        for (ev, cb) in [
            ("message", &on_msg),
            ("error", &on_err),
            ("messageerror", &on_merr),
        ] {
            let _ = add_fn.call2(&worker, &JsValue::from_str(ev), cb.as_ref().unchecked_ref());
        }
        slot.listeners.push((worker.clone(), "message", on_msg));
        slot.listeners.push((worker.clone(), "error", on_err));
        slot.listeners
            .push((worker.clone(), "messageerror", on_merr));
        slot.worker = Some(worker);
        Ok(())
    }
}

impl WorkerTransport for BrowserWorkerTransport {
    fn capabilities(&self) -> WebComputeCapabilities {
        self.caps
    }
    fn worker_count(&self) -> usize {
        self.slots.len()
    }

    fn dispatch(&mut self, worker_idx: usize, req: WorkerTaskRequest) -> Result<(), FormaError> {
        self.ensure_worker(worker_idx).map_err(jserr)?;
        let slot = self
            .slots
            .get_mut(worker_idx)
            .ok_or_else(|| werr("bad slot"))?;
        let worker = slot
            .worker
            .as_ref()
            .ok_or_else(|| werr("worker unavailable"))?;
        if let Ok(mut m) = slot.active.try_borrow_mut() {
            *m = Some(ActiveMeta {
                id: req.id,
                epoch: req.epoch,
                generation: req.generation,
            });
        }
        (|| -> Result<(), JsValue> {
            let msg = js_sys::Object::new();
            jset(&msg, "id", &JsValue::from_f64(req.id.0 as f64))?;
            jset(&msg, "epoch", &JsValue::from_f64(req.epoch as f64))?;
            jset(
                &msg,
                "generation",
                &JsValue::from_f64(req.generation as f64),
            )?;
            jset(&msg, "op", &JsValue::from_str(&req.op))?;
            jset(
                &msg,
                "payload",
                &js_sys::Uint8Array::from(req.payload.as_slice()),
            )?;
            let _ = jfn(worker, "postMessage")?.call1(worker, &msg)?;
            Ok(())
        })()
        .map_err(jserr)
    }

    fn cancel(&mut self, worker_idx: usize, _id: JobId) {
        if let Some(slot) = self.slots.get_mut(worker_idx) {
            slot.terminate();
        }
    }

    fn poll_responses(&mut self) -> Vec<WorkerTaskResponse> {
        self.inbox
            .try_borrow_mut()
            .map(|mut v| std::mem::take(&mut *v))
            .unwrap_or_default()
    }

    fn shutdown(&mut self) {
        for slot in &mut self.slots {
            slot.terminate();
        }
        if self.owns_blob_url {
            self.owns_blob_url = false;
            if let Ok(url_obj) = jget(&js_sys::global(), "URL")
                && let Ok(revoke) = jfn(&url_obj, "revokeObjectURL")
            {
                let _ = revoke.call1(&url_obj, &JsValue::from_str(&self.script_url));
            }
        }
    }
}

fn set_timeout(cb: &js_sys::Function, ms: i32) -> Option<i32> {
    let g = js_sys::global();
    jfn(&g, "setTimeout")
        .ok()?
        .call2(&g, cb, &JsValue::from_f64(f64::from(ms)))
        .ok()?
        .as_f64()
        .map(|v| v as i32)
}

fn clear_timeout(id: i32) {
    let g = js_sys::global();
    if let Ok(f) = jfn(&g, "clearTimeout") {
        let _ = f.call1(&g, &JsValue::from_f64(f64::from(id)));
    }
}

/// Submit a worker task as a JS `Promise`, driven by `setTimeout` so hidden tabs never stall.
pub fn run_worker_task_promise(
    pool: &Rc<RefCell<WorkerComputePool<BrowserWorkerTransport>>>,
    op: &str,
    payload: &[u8],
    require_shared_memory: bool,
    timeout_ms: u32,
) -> js_sys::Promise {
    let op_owned = op.to_owned();
    let payload_owned = payload.to_vec();
    let pool_rc = Rc::clone(pool);
    js_sys::Promise::new(&mut |resolve, reject| {
        let caps = probe_web_compute_capabilities();
        if !caps.worker_supported {
            let _ = reject.call1(
                &JsValue::UNDEFINED,
                &JsValue::from_str("worker-api-unavailable"),
            );
            return;
        }
        if require_shared_memory && let Err(e) = check_shared_memory_ready(caps) {
            let _ = reject.call1(&JsValue::UNDEFINED, &JsValue::from_str(&e.to_string()));
            return;
        }
        sync_clock();
        let timeout_ns = u64::from(timeout_ms).saturating_mul(1_000_000);
        let handle = match pool_rc.try_borrow_mut() {
            Ok(mut p) => match p.try_submit(
                TaskPriority::Interactive,
                1,
                op_owned.clone(),
                payload_owned.clone(),
                Some(timeout_ns),
            ) {
                Ok(h) => h,
                Err(e) => {
                    let _ = reject.call1(&JsValue::UNDEFINED, &JsValue::from_str(&e.to_string()));
                    return;
                }
            },
            Err(_) => {
                let _ = reject.call1(&JsValue::UNDEFINED, &JsValue::from_str("worker pool busy"));
                return;
            }
        };
        let settled = Rc::new(RefCell::new(false));
        let pt = Rc::new(RefCell::new(None::<i32>));
        let dt = Rc::new(RefCell::new(None::<i32>));

        type TimerSlot = Rc<RefCell<Option<Closure<dyn FnMut()>>>>;
        let slot: TimerSlot = Rc::new(RefCell::new(None));
        let slot_to = Rc::clone(&slot);
        let (sd, ptd, pd, rjd, did) = (
            Rc::clone(&settled),
            Rc::clone(&pt),
            Rc::clone(&pool_rc),
            reject.clone(),
            handle.id,
        );
        let on_to = Closure::once_into_js(move || {
            if let Ok(mut d) = sd.try_borrow_mut() {
                if *d {
                    return;
                }
                *d = true;
            }
            if let Some(tid) = ptd.borrow_mut().take() {
                clear_timeout(tid);
            }
            // Break the `slot -> cb -> slot_cb -> slot` cycle immediately on timeout.
            let _ = slot_to.borrow_mut().take();
            if let Ok(mut p) = pd.try_borrow_mut() {
                p.cancel(did);
            }
            let _ = rjd.call1(
                &JsValue::UNDEFINED,
                &JsValue::from_str("worker job timed out"),
            );
        });
        if let Ok(f) = on_to.dyn_into::<js_sys::Function>() {
            *dt.borrow_mut() = set_timeout(&f, timeout_ms.min(i32::MAX as u32) as i32);
        }

        let job_id = handle.id;
        let (sp, ptp, pti, dtp, pp, resp_ok, resp_err) = (
            Rc::clone(&settled),
            Rc::clone(&pt),
            Rc::clone(&pt),
            Rc::clone(&dt),
            Rc::clone(&pool_rc),
            resolve.clone(),
            reject.clone(),
        );
        let slot_cb = Rc::clone(&slot);
        let cb = Closure::wrap(Box::new(move || {
            if *sp.borrow() {
                let _ = slot_cb.borrow_mut().take();
                return;
            }
            sync_clock();
            let hit = pp
                .try_borrow_mut()
                .ok()
                .map(|mut p| p.poll())
                .unwrap_or_default()
                .into_iter()
                .find(|r| r.id() == job_id);
            let term = hit.or_else(|| match handle.status() {
                JobStatus::Pending => None,
                JobStatus::Cancelled => Some(WorkerTaskResponse::Cancelled {
                    id: job_id,
                    epoch: 1,
                    generation: 0,
                }),
                JobStatus::Failed(e) => Some(WorkerTaskResponse::Failed {
                    id: job_id,
                    epoch: 1,
                    generation: 0,
                    error: e,
                }),
                JobStatus::Completed => Some(WorkerTaskResponse::Completed {
                    id: job_id,
                    epoch: 1,
                    generation: 0,
                    payload: Vec::new(),
                }),
            });
            if let Some(r) = term {
                *sp.borrow_mut() = true;
                if let Some(tid) = dtp.borrow_mut().take() {
                    clear_timeout(tid);
                }
                let _ = ptp.borrow_mut().take();
                let _ = slot_cb.borrow_mut().take();
                match r {
                    WorkerTaskResponse::Completed { payload, .. } => {
                        let _ = resp_ok.call1(
                            &JsValue::UNDEFINED,
                            &js_sys::Uint8Array::from(payload.as_slice()),
                        );
                    }
                    WorkerTaskResponse::Cancelled { .. } => {
                        let _ = resp_err.call1(
                            &JsValue::UNDEFINED,
                            &JsValue::from_str("worker job cancelled"),
                        );
                    }
                    WorkerTaskResponse::Failed { error, .. } => {
                        let _ = resp_err
                            .call1(&JsValue::UNDEFINED, &JsValue::from_str(&error.to_string()));
                    }
                    WorkerTaskResponse::Progress { .. } => {}
                }
                return;
            }
            if let Some(f) = slot_cb.borrow().as_ref() {
                *ptp.borrow_mut() = set_timeout(f.as_ref().unchecked_ref(), 10);
            }
        }) as Box<dyn FnMut()>);
        *pti.borrow_mut() = set_timeout(cb.as_ref().unchecked_ref(), 10);
        *slot.borrow_mut() = Some(cb);
    })
}
