//! Reusable browser history and deep-link navigation host (`SPEC-V4-02-R5`).
//!
//! Pure route normalization and an in-memory history stack compile on all targets
//! so host tests verify push/pop/callback round-trips without a DOM; on `wasm32`,
//! [`WebNavigationHost::attach`] binds `window.history`, `window.location`,
//! `popstate`, and `hashchange` with exact listener cleanup on `Drop`.

use std::cell::RefCell;
use std::rc::Rc;

use forma_kernel::FormaError;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::closure::Closure;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::{JsCast, JsValue};
#[cfg(target_arch = "wasm32")]
use web_sys::EventTarget;

/// Upper bound on tracked in-memory history entries (matches `MAX_SIDE_QUEUE_EVENTS`).
const MAX_HISTORY_ENTRIES: usize = 256;

/// Canonical root route.
const ROOT_ROUTE: &str = "/";

fn invalid(reason: &str) -> FormaError {
    FormaError::InvalidOperation {
        reason: reason.to_owned(),
    }
}

/// Normalize a path or fragment route into a canonical same-origin route string.
///
/// Rules:
/// - Rejects any ASCII/Unicode control character (checked before trimming so
///   embedded or trailing `\r`, `\n`, `\t`, `\0` fail closed).
/// - Empty or whitespace-only input, `"/"`, and bare `"#"` (or `"#   "`) map to `"/"`.
/// - Hash routes starting with `'#'` preserve the leading `'#'` verbatim
///   (e.g. `"#case=selection-controls&platform=web"`), maintaining compatibility with
///   `WorkbenchApp::router_hash()` and `scripts/check-web-e2e.sh`.
/// - Non-hash routes:
///   - Reject protocol-relative redirects starting with `"//"`, `"/\\"`, or `"\\"`.
///   - Reject URI schemes containing `':'` before the first `'/'`, `'?'`, or `'#'`
///     (blocks `https://...`, `javascript:...`, `data:...`, `vbscript:...`).
///   - Prepend `'/'` if missing (e.g. `"orders/42"` -> `"/orders/42"`).
///   - Preserve query (`?tab=items`) and fragment (`#sec`) suffixes verbatim.
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if `raw` contains control characters,
/// is protocol-relative (`//...`, `/\...`, `\...`), or carries a URI scheme prefix.
pub fn normalize_route(raw: &str) -> Result<String, FormaError> {
    if raw.chars().any(char::is_control) {
        return Err(invalid("route contains control characters"));
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == ROOT_ROUTE {
        return Ok(String::from(ROOT_ROUTE));
    }
    if let Some(rest) = trimmed.strip_prefix('#') {
        if rest.trim().is_empty() {
            return Ok(String::from(ROOT_ROUTE));
        }
        return Ok(trimmed.to_owned());
    }
    if trimmed.starts_with("//") || trimmed.starts_with("/\\") || trimmed.starts_with('\\') {
        return Err(invalid("protocol-relative route rejected"));
    }
    let prefix_end = trimmed.find(['/', '?', '#']).unwrap_or(trimmed.len());
    if trimmed.get(..prefix_end).is_some_and(|p| p.contains(':')) {
        return Err(invalid("absolute URI scheme rejected in route"));
    }
    if trimmed.starts_with('/') {
        Ok(trimmed.to_owned())
    } else {
        Ok(format!("/{trimmed}"))
    }
}

/// Compose a canonical route string from `window.location` parts.
///
/// At root paths (`""`, `"/"`, `"/index.html"`), a non-empty fragment other than `"#"`
/// is returned standalone (e.g. `"#case=selection-controls"`) so hash routers round-trip
/// cleanly even when query params like `?font=...` are present; empty or bare `"#"`
/// fragments normalize `""` and `"/index.html"` to `"/"`.
///
/// **Root `/?query#hash` asymmetry:** non-demo callers hosted at `/` or `/index.html`
/// that need query parameters preserved alongside a non-empty hash fragment must read
/// `window.location.search` separately; non-root paths return `"{pathname}{search}{hash}"`
/// (omitting empty or bare `"#"` fragment).
#[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
pub(crate) fn extract_route_from_parts(pathname: &str, search: &str, hash: &str) -> String {
    let h = hash.trim();
    let has_hash = !h.is_empty() && h != "#";
    let p = if pathname.is_empty() || pathname == "/index.html" {
        ROOT_ROUTE
    } else {
        pathname
    };
    if has_hash {
        if p == ROOT_ROUTE {
            return h.to_owned();
        }
        return format!("{p}{search}{h}");
    }
    format!("{p}{search}")
}

type RouteChangeCallback = Rc<RefCell<Box<dyn FnMut(String)>>>;

struct NavigationState {
    /// Always contains at least 1 normalized entry.
    stack: Vec<String>,
    /// Index of current entry within `stack`.
    index: usize,
    callbacks: Vec<RouteChangeCallback>,
}

impl NavigationState {
    fn new(initial: String) -> Self {
        Self {
            stack: vec![initial],
            index: 0,
            callbacks: Vec::new(),
        }
    }

    fn current(&self) -> String {
        self.stack
            .get(self.index)
            .cloned()
            .unwrap_or_else(|| String::from(ROOT_ROUTE))
    }

    fn can_go_back(&self) -> bool {
        self.index > 0
    }

    fn push_normalized(&mut self, route: String) {
        if self.index + 1 < self.stack.len() {
            self.stack.truncate(self.index + 1);
        }
        self.stack.push(route);
        if self.stack.len() > MAX_HISTORY_ENTRIES {
            let overflow = self.stack.len() - MAX_HISTORY_ENTRIES;
            self.stack.drain(..overflow);
        }
        self.index = self.stack.len().saturating_sub(1);
    }

    fn replace_normalized(&mut self, route: String) {
        if let Some(slot) = self.stack.get_mut(self.index) {
            *slot = route;
        } else {
            self.stack.clear();
            self.stack.push(route);
            self.index = 0;
        }
    }

    #[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
    fn record_external_route(&mut self, next: String) -> bool {
        if self.current() == next {
            return false;
        }
        if self.index > 0
            && self.stack.get(self.index - 1).map(String::as_str) == Some(next.as_str())
        {
            self.index -= 1;
        } else if self.stack.get(self.index + 1).map(String::as_str) == Some(next.as_str()) {
            self.index += 1;
        } else if let Some(pos) = self.stack.iter().rposition(|entry| entry == &next) {
            self.index = pos;
        } else {
            self.push_normalized(next);
        }
        true
    }
}

fn notify_callbacks(state: &Rc<RefCell<NavigationState>>, route: &str) {
    // Snapshot Rc handles and release the RefCell borrow on `state` first so
    // callbacks may safely call `current_route`, `push_route`, `pop_route`, or
    // `on_route_change` without panicking on a double borrow.
    let listeners: Vec<RouteChangeCallback> = state.borrow().callbacks.clone();
    for listener in listeners {
        if let Ok(mut cb) = listener.try_borrow_mut() {
            cb(route.to_owned());
        }
    }
}

#[cfg(target_arch = "wasm32")]
type EventClosure = Closure<dyn FnMut(web_sys::Event)>;
#[cfg(target_arch = "wasm32")]
type ListenerEntry = (EventTarget, &'static str, EventClosure);

#[cfg(target_arch = "wasm32")]
struct BrowserBinding {
    history: web_sys::History,
    location: web_sys::Location,
}

#[cfg(target_arch = "wasm32")]
fn register_nav_listener(
    listeners: &mut Vec<ListenerEntry>,
    target: &EventTarget,
    name: &'static str,
    mut handler: impl FnMut(web_sys::Event) + 'static,
) -> Result<(), FormaError> {
    let callback: EventClosure = Closure::wrap(Box::new(move |event: web_sys::Event| {
        handler(event);
    }));
    target
        .add_event_listener_with_callback(name, callback.as_ref().unchecked_ref())
        .map_err(|_| invalid(&format!("failed to register {name} listener")))?;
    listeners.push((target.clone(), name, callback));
    Ok(())
}

#[cfg(target_arch = "wasm32")]
fn read_location_route(location: &web_sys::Location) -> String {
    let pathname = location.pathname().unwrap_or_default();
    let search = location.search().unwrap_or_default();
    let hash = location.hash().unwrap_or_default();
    extract_route_from_parts(&pathname, &search, &hash)
}

#[cfg(target_arch = "wasm32")]
fn handle_browser_route_event(state: &Rc<RefCell<NavigationState>>, location: &web_sys::Location) {
    let next = read_location_route(location);
    if state.borrow_mut().record_external_route(next.clone()) {
        notify_callbacks(state, &next);
    }
}

/// Reusable browser history and deep-link navigation host (`SPEC-V4-02-R5`).
///
/// Runs a pure in-memory history stack on all targets (for host unit testing and
/// headless embedding). On `wasm32`, [`Self::attach`] binds `window.history`,
/// `window.location`, `popstate`, and `hashchange`, removing all DOM listeners
/// on [`Drop`].
pub struct WebNavigationHost {
    state: Rc<RefCell<NavigationState>>,
    #[cfg(target_arch = "wasm32")]
    browser: Option<BrowserBinding>,
    #[cfg(target_arch = "wasm32")]
    listeners: Vec<ListenerEntry>,
}

impl Default for WebNavigationHost {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(target_arch = "wasm32")]
impl Drop for WebNavigationHost {
    fn drop(&mut self) {
        for (target, name, closure) in self.listeners.drain(..) {
            let _ =
                target.remove_event_listener_with_callback(name, closure.as_ref().unchecked_ref());
        }
    }
}

impl WebNavigationHost {
    /// Construct an unattached host initialized at `"/"`.
    #[must_use]
    pub fn new() -> Self {
        Self {
            state: Rc::new(RefCell::new(NavigationState::new(String::from(ROOT_ROUTE)))),
            #[cfg(target_arch = "wasm32")]
            browser: None,
            #[cfg(target_arch = "wasm32")]
            listeners: Vec::new(),
        }
    }

    /// Construct an unattached host initialized at normalized `route`.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `route` is invalid.
    pub fn with_initial_route(route: &str) -> Result<Self, FormaError> {
        let initial = normalize_route(route)?;
        Ok(Self {
            state: Rc::new(RefCell::new(NavigationState::new(initial))),
            #[cfg(target_arch = "wasm32")]
            browser: None,
            #[cfg(target_arch = "wasm32")]
            listeners: Vec::new(),
        })
    }

    /// Attach to browser `window.history`, `window.location`, `popstate`, and `hashchange`.
    ///
    /// Removes all registered DOM event listeners automatically when dropped.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `window`, `history`, or DOM listener
    /// registration fails.
    #[cfg(target_arch = "wasm32")]
    pub fn attach() -> Result<Self, FormaError> {
        let window = web_sys::window().ok_or_else(|| invalid("no browser window"))?;
        let history = window
            .history()
            .map_err(|_| invalid("window.history unavailable"))?;
        let location = window.location();
        let initial = read_location_route(&location);
        let state = Rc::new(RefCell::new(NavigationState::new(initial)));
        let mut listeners: Vec<ListenerEntry> = Vec::new();
        let target: &EventTarget = window.as_ref();

        let attach_res: Result<(), FormaError> = (|| {
            register_nav_listener(&mut listeners, target, "popstate", {
                let st = Rc::clone(&state);
                let loc = location.clone();
                move |_event: web_sys::Event| {
                    handle_browser_route_event(&st, &loc);
                }
            })?;
            register_nav_listener(&mut listeners, target, "hashchange", {
                let st = Rc::clone(&state);
                let loc = location.clone();
                move |_event: web_sys::Event| {
                    handle_browser_route_event(&st, &loc);
                }
            })?;
            Ok(())
        })();
        if let Err(err) = attach_res {
            for (target, name, closure) in listeners.drain(..) {
                let _ = target
                    .remove_event_listener_with_callback(name, closure.as_ref().unchecked_ref());
            }
            return Err(err);
        }

        Ok(Self {
            state,
            browser: Some(BrowserBinding { history, location }),
            listeners,
        })
    }

    /// Return the current canonical route.
    ///
    /// On attached `wasm32` hosts this reads live `window.location` so synchronous
    /// script mutations before event delivery are immediately visible.
    #[must_use]
    pub fn current_route(&self) -> String {
        #[cfg(target_arch = "wasm32")]
        if let Some(binding) = &self.browser {
            return read_location_route(&binding.location);
        }
        self.state.borrow().current()
    }

    /// Push a normalized route onto the history stack without firing `on_route_change`.
    ///
    /// Matches browser `History.pushState`: on attached `wasm32` hosts the browser call
    /// runs before mutating the in-memory shadow stack so errors leave state untouched.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `route` is invalid or `pushState` fails.
    pub fn push_route(&self, route: &str) -> Result<(), FormaError> {
        let normalized = normalize_route(route)?;
        #[cfg(target_arch = "wasm32")]
        if let Some(binding) = &self.browser {
            binding
                .history
                .push_state_with_url(&JsValue::from_str(&normalized), "", Some(&normalized))
                .map_err(|_| invalid("history.pushState failed"))?;
        }
        self.state.borrow_mut().push_normalized(normalized);
        Ok(())
    }

    /// Replace the current route in place without firing `on_route_change`.
    ///
    /// Matches browser `History.replaceState`: on attached `wasm32` hosts the browser call
    /// runs before mutating the in-memory shadow stack so errors leave state untouched.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `route` is invalid or `replaceState` fails.
    pub fn replace_route(&self, route: &str) -> Result<(), FormaError> {
        let normalized = normalize_route(route)?;
        #[cfg(target_arch = "wasm32")]
        if let Some(binding) = &self.browser {
            binding
                .history
                .replace_state_with_url(&JsValue::from_str(&normalized), "", Some(&normalized))
                .map_err(|_| invalid("history.replaceState failed"))?;
        }
        self.state.borrow_mut().replace_normalized(normalized);
        Ok(())
    }

    /// Pop back one history entry, returning the target route if one existed.
    ///
    /// On attached `wasm32` hosts this invokes `history.back()` and lets `popstate`
    /// commit the traversal and fire `on_route_change` once. On host or unattached
    /// instances it steps the in-memory index and notifies listeners immediately.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `history.back()` fails.
    pub fn pop_route(&self) -> Result<Option<String>, FormaError> {
        let target = {
            let st = self.state.borrow();
            if !st.can_go_back() {
                return Ok(None);
            }
            st.stack.get(st.index - 1).cloned()
        };
        let Some(target) = target else {
            return Ok(None);
        };
        #[cfg(target_arch = "wasm32")]
        if let Some(binding) = &self.browser {
            binding
                .history
                .back()
                .map_err(|_| invalid("history.back failed"))?;
            return Ok(Some(target));
        }
        {
            let mut st = self.state.borrow_mut();
            if st.can_go_back() {
                st.index -= 1;
            }
        }
        notify_callbacks(&self.state, &target);
        Ok(Some(target))
    }

    /// Whether there is a previous entry to pop back to.
    #[must_use]
    pub fn can_go_back(&self) -> bool {
        self.state.borrow().can_go_back()
    }

    /// Number of entries currently tracked in memory.
    #[must_use]
    pub fn history_len(&self) -> usize {
        self.state.borrow().stack.len()
    }

    /// Register a callback invoked when history traversal updates the active route.
    pub fn on_route_change(&self, cb: impl FnMut(String) + 'static) {
        self.state
            .borrow_mut()
            .callbacks
            .push(Rc::new(RefCell::new(Box::new(cb))));
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn web_navigation_host_push_and_pop_roundtrip() {
        let host = WebNavigationHost::new();
        assert_eq!(host.current_route(), "/");
        assert!(!host.can_go_back());
        assert_eq!(host.history_len(), 1);

        let events = Rc::new(RefCell::new(Vec::new()));
        let events_cb = Rc::clone(&events);
        host.on_route_change(move |route| {
            events_cb.borrow_mut().push(route);
        });

        host.push_route("/orders/42").expect("push /orders/42");
        assert_eq!(host.current_route(), "/orders/42");
        assert!(host.can_go_back());
        assert_eq!(host.history_len(), 2);
        assert!(
            events.borrow().is_empty(),
            "push_route must not emit on_route_change"
        );

        host.push_route("settings/profile?tab=a")
            .expect("push relative route");
        assert_eq!(host.current_route(), "/settings/profile?tab=a");
        assert_eq!(host.history_len(), 3);

        let popped = host.pop_route().expect("pop to /orders/42");
        assert_eq!(popped.as_deref(), Some("/orders/42"));
        assert_eq!(host.current_route(), "/orders/42");
        assert_eq!(*events.borrow(), vec!["/orders/42"]);

        host.push_route("/new")
            .expect("push /new truncates forward");
        assert_eq!(host.history_len(), 3);
        assert_eq!(
            host.pop_route().expect("pop 1").as_deref(),
            Some("/orders/42")
        );
        assert_eq!(host.pop_route().expect("pop 2").as_deref(), Some("/"));
        assert_eq!(host.pop_route().expect("pop at root"), None);
        assert_eq!(*events.borrow(), vec!["/orders/42", "/orders/42", "/"]);
    }

    #[test]
    fn web_navigation_host_replace_and_hash_routes_preserve_fragment() {
        let host = WebNavigationHost::with_initial_route("/").expect("initial root");
        let events = Rc::new(RefCell::new(Vec::new()));
        let events_cb = Rc::clone(&events);
        host.on_route_change(move |route| {
            events_cb.borrow_mut().push(route);
        });

        host.replace_route("#case=selection-controls&platform=web")
            .expect("replace hash route");
        assert_eq!(host.history_len(), 1);
        assert_eq!(
            host.current_route(),
            "#case=selection-controls&platform=web"
        );
        assert!(events.borrow().is_empty());

        assert_eq!(
            extract_route_from_parts("/", "?font=./f.ttf", "#case=selection-controls"),
            "#case=selection-controls"
        );
        assert_eq!(extract_route_from_parts("/index.html", "", "#"), "/");
        assert_eq!(
            extract_route_from_parts("/orders/42", "?tab=items", "#top"),
            "/orders/42?tab=items#top"
        );
        assert_eq!(extract_route_from_parts("", "?a=1", ""), "/?a=1");
    }

    #[test]
    fn normalize_route_rejects_unsafe_and_control_inputs() {
        for bad in [
            "https://evil.com",
            "//evil.com/x",
            "/\\evil.com",
            "\\\\evil.com",
            "\\evil.com",
            "javascript:alert(1)",
            "data:text/html,x",
            "vbscript:msgbox(1)",
            "/a\nb",
            "/a\rb",
            "/a\tb",
            "/a\0",
        ] {
            assert!(
                matches!(
                    normalize_route(bad),
                    Err(FormaError::InvalidOperation { .. })
                ),
                "expected InvalidOperation for {bad:?}"
            );
        }

        assert_eq!(normalize_route("").expect("empty"), ROOT_ROUTE);
        assert_eq!(normalize_route("#").expect("bare hash"), ROOT_ROUTE);
        assert_eq!(normalize_route("#   ").expect("ws hash"), ROOT_ROUTE);
        assert_eq!(normalize_route("   ").expect("whitespace"), ROOT_ROUTE);
        assert_eq!(normalize_route("/").expect("root"), ROOT_ROUTE);
        assert_eq!(
            normalize_route("/foo:bar").expect("colon in path"),
            "/foo:bar"
        );
        assert_eq!(
            normalize_route("orders/12:00").expect("colon after slash"),
            "/orders/12:00"
        );
        assert_eq!(
            normalize_route("#case=a&time=12:00").expect("hash with colon"),
            "#case=a&time=12:00"
        );
    }

    #[test]
    fn web_navigation_host_callback_reentrancy_and_external_dedup() {
        let host = Rc::new(WebNavigationHost::new());
        host.push_route("/first").expect("push /first");
        host.push_route("/second").expect("push /second");

        let observed = Rc::new(RefCell::new(Vec::new()));
        let fired_once = Rc::new(RefCell::new(false));
        let host_cb = Rc::clone(&host);
        let observed_cb = Rc::clone(&observed);
        let fired_once_cb = Rc::clone(&fired_once);

        host.on_route_change(move |route| {
            let cur = host_cb.current_route();
            observed_cb.borrow_mut().push(format!("{route}|{cur}"));
            let mut already = fired_once_cb.borrow_mut();
            if !*already {
                *already = true;
                drop(already);
                host_cb.on_route_change(|_next| {});
                host_cb
                    .push_route("/from-cb")
                    .expect("reentrant push_route must not panic");
            }
        });

        let popped = host.pop_route().expect("pop triggers reentrant cb");
        assert_eq!(popped.as_deref(), Some("/first"));
        assert_eq!(*observed.borrow(), vec!["/first|/first"]);
        assert_eq!(host.current_route(), "/from-cb");

        // External route dedup and back/forward index tracking without growing stack.
        let mut st = host.state.borrow_mut();
        let len_before = st.stack.len();
        assert!(!st.record_external_route(String::from("/from-cb")));
        assert_eq!(st.stack.len(), len_before);
        assert!(st.record_external_route(String::from("/first")));
        assert_eq!(st.stack.len(), len_before);
        assert!(!st.record_external_route(String::from("/first")));
        assert!(st.record_external_route(String::from("/from-cb")));
        assert_eq!(st.stack.len(), len_before);
    }

    #[test]
    fn web_navigation_host_caps_history_at_limit() {
        let host = WebNavigationHost::new();
        for i in 0..(MAX_HISTORY_ENTRIES + 20) {
            host.push_route(&format!("/page/{i}"))
                .expect("push within loop");
        }
        assert_eq!(host.history_len(), MAX_HISTORY_ENTRIES);
        assert_eq!(
            host.current_route(),
            format!("/page/{}", MAX_HISTORY_ENTRIES + 19)
        );
    }
}
