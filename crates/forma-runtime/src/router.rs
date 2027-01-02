//! Framework-level navigation router, guards, deep-link dispatcher, and history stack
//! (`SPEC-V4-04-R5`, `PC-03`).
//!
//! Ported from Wave 37 T3's root-preserving `RouteStack` truncation invariant and
//! `web/navigation.rs` route normalization so web, desktop, and mobile shells share a
//! single security-hardened source of truth (`ADR-017`).

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use forma_kernel::FormaError;

/// Maximum retained history entries on the navigation stack (preserves root at index 0).
pub const MAX_ROUTE_STACK_DEPTH: usize = 64;
/// Maximum nested parent-child route depth.
pub const MAX_ROUTE_DEPTH: usize = 16;
/// Maximum dynamic path parameters extracted for a single match.
pub const MAX_ROUTER_PARAMS: usize = 32;
/// Maximum sequential guard redirects before failing closed as a cycle.
pub const MAX_ROUTE_REDIRECTS: usize = 8;

const ROOT_ROUTE: &str = "/";
const BLOCKED_SCHEMES: &[&str] = &["javascript", "data", "vbscript", "file", "http", "https"];

fn invalid(reason: impl Into<String>) -> FormaError {
    FormaError::InvalidOperation {
        reason: reason.into(),
    }
}

/// Normalize a path or fragment route into a canonical same-origin route string.
///
/// Rules:
/// - Rejects any ASCII/Unicode control character (checked before trimming).
/// - Empty or whitespace-only input, `"/"`, and bare `"#"` map to `"/"`.
/// - Hash routes starting with `'#'` preserve the leading `'#'` verbatim.
/// - Non-hash routes reject `"//"`, `"/\\"`, `"\\"`, and URI schemes containing `':'`
///   before the first `'/'`, `'?'`, or `'#'`; prepend `'/'` if missing.
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if `raw` violates same-origin safety rules.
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

/// Join a parent route pattern and child segment into a normalized absolute pattern.
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] on control chars or invalid characters.
pub fn join_route_pattern(parent: Option<&str>, child: &str) -> Result<String, FormaError> {
    if child.chars().any(char::is_control) {
        return Err(invalid("route pattern contains control characters"));
    }
    let clean_child = child.trim().trim_matches('/');
    let Some(parent_raw) = parent else {
        return if clean_child.is_empty() {
            Ok(String::from(ROOT_ROUTE))
        } else {
            Ok(format!("/{clean_child}"))
        };
    };
    if parent_raw.chars().any(char::is_control) {
        return Err(invalid("parent route pattern contains control characters"));
    }
    let clean_parent = parent_raw.trim().trim_matches('/');
    if clean_parent.is_empty() && clean_child.is_empty() {
        Ok(String::from(ROOT_ROUTE))
    } else if clean_parent.is_empty() {
        Ok(format!("/{clean_child}"))
    } else if clean_child.is_empty() {
        Ok(format!("/{clean_parent}"))
    } else {
        Ok(format!("/{clean_parent}/{clean_child}"))
    }
}

/// Resolved match for a route path including nested pattern chain, params, query, and fragment.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RouteMatch {
    /// Canonical route string as stored on the navigation stack.
    pub route: String,
    /// Matched route pattern (`route` path itself when no registered pattern matched).
    pub pattern: String,
    /// Outer-to-inner matched nested route patterns.
    pub nested_chain: Vec<String>,
    /// Extracted dynamic path parameters (e.g. `:id` -> `"7"`).
    pub params: BTreeMap<String, String>,
    /// Parsed query string key/value pairs.
    pub query: BTreeMap<String, String>,
    /// Optional URL fragment without leading `'#'`.
    pub fragment: Option<String>,
}

/// Registered route definition supporting parent nesting and guards.
#[derive(Clone)]
pub struct RouteDefinition {
    /// Local route pattern (or full path when `parent` is `None`).
    pub pattern: String,
    /// Optional resolved parent route pattern.
    pub parent: Option<String>,
    /// Guards invoked when entering this route (after parent guards).
    pub guards: Vec<Arc<dyn RouteGuard>>,
}

impl fmt::Debug for RouteDefinition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RouteDefinition")
            .field("pattern", &self.pattern)
            .field("parent", &self.parent)
            .field("guard_count", &self.guards.len())
            .finish()
    }
}

/// Decision returned by a [`RouteGuard`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GuardDecision {
    /// Allow navigation to proceed.
    Allow,
    /// Deny navigation and leave the current stack unchanged.
    Deny {
        /// Human-readable denial reason.
        reason: String,
    },
    /// Redirect navigation to another route (bounded by [`MAX_ROUTE_REDIRECTS`]).
    Redirect(String),
}

/// Context passed to [`RouteGuard::check`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteContext {
    /// Previous active route, if any.
    pub from: Option<String>,
    /// Candidate target route.
    pub to: String,
    /// Extracted path parameters for `to`.
    pub params: BTreeMap<String, String>,
    /// Parsed query parameters for `to`.
    pub query: BTreeMap<String, String>,
}

/// Navigation guard executed outer-to-inner before committing a route transition.
pub trait RouteGuard: Send + Sync {
    /// Evaluate whether the transition described by `ctx` may proceed.
    fn check(&self, ctx: &RouteContext) -> GuardDecision;
}

/// Outcome of a navigation command on [`Router`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NavigationOutcome {
    /// Pushed target route onto the stack.
    Pushed {
        /// Active route after push.
        route: String,
        /// Stack depth after push.
        depth: usize,
    },
    /// Replaced top route on the stack.
    Replaced {
        /// Active route after replace.
        route: String,
        /// Stack depth after replace.
        depth: usize,
    },
    /// Popped back to the previous route on the stack.
    Popped {
        /// Active route after pop.
        route: String,
        /// Stack depth after pop.
        depth: usize,
    },
    /// Guard redirected navigation to `target`.
    Redirected {
        /// Final route committed after redirect(s).
        target: String,
        /// Stack depth after commit.
        depth: usize,
    },
    /// Guard denied navigation; stack left unchanged.
    GuardDenied {
        /// Blocked route target.
        target: String,
        /// Denial reason returned by the guard.
        reason: String,
    },
    /// No previous entry remains (already at root).
    NoBackEntry,
}

#[derive(Clone)]
struct CompiledRoute {
    pattern: String,
    parent: Option<String>,
    segments: Vec<String>,
    guards: Vec<Arc<dyn RouteGuard>>,
}

/// Framework-level navigation stack and guard/deep-link dispatcher (`SPEC-V4-04-R5`).
pub struct Router {
    entries: Vec<String>,
    routes: Vec<CompiledRoute>,
    route_patterns: Vec<String>,
    allowed_schemes: Vec<String>,
}

impl fmt::Debug for Router {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Router")
            .field("entries", &self.entries)
            .field("route_count", &self.routes.len())
            .field("allowed_schemes", &self.allowed_schemes)
            .finish()
    }
}

impl Router {
    /// Create a router initialized at `initial_route`.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `initial_route` fails [`normalize_route`].
    pub fn new(initial_route: &str) -> Result<Self, FormaError> {
        let initial = normalize_route(initial_route)?;
        Ok(Self {
            entries: vec![initial],
            routes: Vec::new(),
            route_patterns: Vec::new(),
            allowed_schemes: Vec::new(),
        })
    }

    /// Restore a router from serialized stack entries, validating every entry and preserving
    /// Wave 37 T3's root-plus-newest-tail truncation invariant.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if any entry or `fallback` fails [`normalize_route`].
    pub fn from_entries(entries: Vec<String>, fallback: String) -> Result<Self, FormaError> {
        if entries.is_empty() {
            return Self::new(&fallback);
        }
        let mut normalized = Vec::with_capacity(entries.len());
        for entry in entries {
            normalized.push(normalize_route(&entry)?);
        }
        if normalized.len() > MAX_ROUTE_STACK_DEPTH {
            let keep_tail = MAX_ROUTE_STACK_DEPTH.saturating_sub(1);
            let tail_start = normalized.len().saturating_sub(keep_tail);
            let mut trimmed = Vec::with_capacity(MAX_ROUTE_STACK_DEPTH);
            let mut iter = normalized.into_iter();
            if let Some(root) = iter.next() {
                trimmed.push(root);
            }
            trimmed.extend(iter.skip(tail_start.saturating_sub(1)));
            trimmed.truncate(MAX_ROUTE_STACK_DEPTH);
            normalized = trimmed;
        }
        Ok(Self {
            entries: normalized,
            routes: Vec::new(),
            route_patterns: Vec::new(),
            allowed_schemes: Vec::new(),
        })
    }

    /// Register a route definition (optionally nested under an already-registered `parent`).
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if the parent is unknown, nesting exceeds
    /// [`MAX_ROUTE_DEPTH`], or the joined pattern collides with an existing route.
    pub fn register_route(&mut self, def: RouteDefinition) -> Result<(), FormaError> {
        let joined = join_route_pattern(def.parent.as_deref(), &def.pattern)?;
        if let Some(parent_raw) = def.parent.as_deref() {
            let parent_norm = join_route_pattern(None, parent_raw)?;
            if !self.route_patterns.iter().any(|p| p == &parent_norm) {
                return Err(invalid(format!("unknown parent route `{parent_norm}`")));
            }
            let depth = self.pattern_depth(&parent_norm).saturating_add(1);
            if depth > MAX_ROUTE_DEPTH {
                return Err(invalid(format!(
                    "route nesting depth exceeds {MAX_ROUTE_DEPTH}"
                )));
            }
        }
        if self.route_patterns.iter().any(|p| p == &joined) {
            return Err(invalid(format!("duplicate route pattern `{joined}`")));
        }
        let parent_norm = match def.parent.as_deref() {
            Some(p) => Some(join_route_pattern(None, p)?),
            None => None,
        };
        let segments = split_segments(&joined);
        if !self.route_patterns.iter().any(|p| p == &joined) {
            self.route_patterns.push(joined.clone());
        }
        self.routes.push(CompiledRoute {
            pattern: joined,
            parent: parent_norm,
            segments,
            guards: def.guards,
        });
        Ok(())
    }

    /// Allow a custom deep-link URI scheme (RFC 3986 syntax, rejecting dangerous/web schemes).
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `scheme` is syntactically invalid or blocklisted.
    pub fn allow_scheme(&mut self, scheme: &str) -> Result<(), FormaError> {
        let mut bytes = scheme.bytes();
        let Some(first) = bytes.next() else {
            return Err(invalid("deep-link scheme must not be empty"));
        };
        if !first.is_ascii_alphabetic() {
            return Err(invalid("deep-link scheme must start with an ASCII letter"));
        }
        if !bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.')) {
            return Err(invalid("deep-link scheme contains invalid characters"));
        }
        let lower = scheme.to_ascii_lowercase();
        if BLOCKED_SCHEMES.contains(&lower.as_str()) {
            return Err(invalid(format!("deep-link scheme `{lower}` is disallowed")));
        }
        if !self.allowed_schemes.iter().any(|s| s == &lower) {
            self.allowed_schemes.push(lower);
        }
        Ok(())
    }

    /// Validate and dispatch a custom-scheme deep link (`<scheme>://<authority>[/<path>][?q][#f]`).
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] for unknown schemes, control chars, backslashes,
    /// empty authority, `userinfo@`, `:port`, raw `..`, or percent-encoded dot-dot segments.
    pub fn dispatch_deep_link(&mut self, raw_uri: &str) -> Result<NavigationOutcome, FormaError> {
        if raw_uri.chars().any(char::is_control) || raw_uri.contains('\\') {
            return Err(invalid("deep-link contains control chars or backslash"));
        }
        let Some((scheme, rest)) = raw_uri.split_once("://") else {
            return Err(invalid("deep-link missing allowed scheme:// prefix"));
        };
        let lower_scheme = scheme.to_ascii_lowercase();
        if !self.allowed_schemes.iter().any(|s| s == &lower_scheme) {
            return Err(invalid(format!(
                "deep-link scheme `{lower_scheme}` is not allowed"
            )));
        }
        let (path_part, fragment_suffix) = match rest.split_once('#') {
            Some((p, f)) => (p, Some(f)),
            None => (rest, None),
        };
        let (authority_and_path, query_suffix) = match path_part.split_once('?') {
            Some((ap, q)) => (ap, Some(q)),
            None => (path_part, None),
        };
        let (authority, tail_path) = match authority_and_path.split_once('/') {
            Some((a, p)) => (a, Some(p)),
            None => (authority_and_path, None),
        };
        if authority.is_empty() || authority.contains('@') || authority.contains(':') {
            return Err(invalid(
                "deep-link authority must be non-empty without userinfo or port",
            ));
        }
        if has_path_traversal(authority) {
            return Err(invalid("deep-link authority contains path traversal"));
        }
        if let Some(tail) = tail_path
            && has_path_traversal(tail)
        {
            return Err(invalid("deep-link path contains path traversal"));
        }
        let mut normalized = format!("/{authority}");
        if let Some(tail) = tail_path
            && !tail.is_empty()
        {
            normalized.push('/');
            normalized.push_str(tail);
        }
        if let Some(q) = query_suffix {
            normalized.push('?');
            normalized.push_str(q);
        }
        if let Some(f) = fragment_suffix {
            normalized.push('#');
            normalized.push_str(f);
        }
        self.push(&normalized)
    }

    /// Push a route onto the stack after running nested outer-to-inner guards.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] on invalid route syntax or redirect cycle/overflow.
    pub fn push(&mut self, raw_route: &str) -> Result<NavigationOutcome, FormaError> {
        self.navigate(raw_route, false)
    }

    /// Replace the top stack entry after running nested outer-to-inner guards.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] on invalid route syntax or redirect cycle/overflow.
    pub fn replace(&mut self, raw_route: &str) -> Result<NavigationOutcome, FormaError> {
        self.navigate(raw_route, true)
    }

    /// Pop the top route after running enter guards on the previous entry.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if a guard triggers a redirect cycle/overflow.
    pub fn pop(&mut self) -> Result<NavigationOutcome, FormaError> {
        if self.entries.len() <= 1 {
            return Ok(NavigationOutcome::NoBackEntry);
        }
        let prev = self.entries[self.entries.len() - 2].clone();
        match self.run_guards(&prev)? {
            ResolvedGuard::Allow => {
                let _ = self.entries.pop();
                Ok(NavigationOutcome::Popped {
                    route: prev,
                    depth: self.entries.len(),
                })
            }
            ResolvedGuard::Deny { target, reason } => {
                Ok(NavigationOutcome::GuardDenied { target, reason })
            }
            ResolvedGuard::Redirect(target) => {
                self.commit_entry(target.clone(), true);
                Ok(NavigationOutcome::Redirected {
                    target,
                    depth: self.entries.len(),
                })
            }
        }
    }

    /// Alias for [`Self::pop`] for OS back-button/gesture handlers.
    ///
    /// # Errors
    /// Same as [`Self::pop`].
    pub fn handle_back(&mut self) -> Result<NavigationOutcome, FormaError> {
        self.pop()
    }

    /// Resolve and return the active [`RouteMatch`] (owned copy).
    #[must_use]
    pub fn current(&self) -> RouteMatch {
        let route = self.current_route();
        self.resolve_match(&route)
    }

    /// Return the active canonical route string.
    #[must_use]
    pub fn current_route(&self) -> String {
        self.entries
            .last()
            .cloned()
            .unwrap_or_else(|| String::from(ROOT_ROUTE))
    }

    /// Return an owned snapshot of all stack entries (index 0 is root).
    #[must_use]
    pub fn to_entries(&self) -> Vec<String> {
        self.entries.clone()
    }

    /// Current stack depth.
    #[must_use]
    pub fn depth(&self) -> usize {
        self.entries.len()
    }

    /// Whether [`Self::pop`] has a previous entry to return to.
    #[must_use]
    pub fn can_go_back(&self) -> bool {
        self.entries.len() > 1
    }

    fn navigate(
        &mut self,
        raw_route: &str,
        replace: bool,
    ) -> Result<NavigationOutcome, FormaError> {
        let normalized = normalize_route(raw_route)?;
        match self.run_guards(&normalized)? {
            ResolvedGuard::Allow => {
                self.commit_entry(normalized.clone(), replace);
                if replace {
                    Ok(NavigationOutcome::Replaced {
                        route: normalized,
                        depth: self.entries.len(),
                    })
                } else {
                    Ok(NavigationOutcome::Pushed {
                        route: normalized,
                        depth: self.entries.len(),
                    })
                }
            }
            ResolvedGuard::Redirect(target) => {
                self.commit_entry(target.clone(), replace);
                Ok(NavigationOutcome::Redirected {
                    target,
                    depth: self.entries.len(),
                })
            }
            ResolvedGuard::Deny { target, reason } => {
                Ok(NavigationOutcome::GuardDenied { target, reason })
            }
        }
    }

    fn commit_entry(&mut self, route: String, replace: bool) {
        if replace {
            if let Some(last) = self.entries.last_mut() {
                *last = route;
            } else {
                self.entries.push(route);
            }
            return;
        }
        if self.entries.len() >= MAX_ROUTE_STACK_DEPTH && self.entries.len() > 1 {
            // Preserve root route at index 0 while evicting the oldest non-root entry.
            self.entries.remove(1);
        }
        self.entries.push(route);
    }

    fn run_guards(&self, initial_target: &str) -> Result<ResolvedGuard, FormaError> {
        let from = self.entries.last().cloned();
        let mut target = initial_target.to_owned();
        let mut redirected = false;
        let mut seen: Vec<String> = Vec::new();
        for _ in 0..=MAX_ROUTE_REDIRECTS {
            if seen.iter().any(|s| s == &target) {
                return Err(invalid(format!("route redirect cycle at `{target}`")));
            }
            seen.push(target.clone());
            let matched = self.resolve_match(&target);
            let ctx = RouteContext {
                from: from.clone(),
                to: target.clone(),
                params: matched.params.clone(),
                query: matched.query.clone(),
            };
            let mut next_redirect = None;
            for pat in &matched.nested_chain {
                if let Some(route_def) = self.routes.iter().find(|r| &r.pattern == pat) {
                    for guard in &route_def.guards {
                        match guard.check(&ctx) {
                            GuardDecision::Allow => {}
                            GuardDecision::Deny { reason } => {
                                return Ok(ResolvedGuard::Deny { target, reason });
                            }
                            GuardDecision::Redirect(dest) => {
                                let dest_norm = normalize_route(&dest)?;
                                next_redirect = Some(dest_norm);
                                break;
                            }
                        }
                    }
                }
                if next_redirect.is_some() {
                    break;
                }
            }
            if let Some(dest) = next_redirect {
                redirected = true;
                target = dest;
                continue;
            }
            return Ok(if redirected {
                ResolvedGuard::Redirect(target)
            } else {
                ResolvedGuard::Allow
            });
        }
        Err(invalid(format!(
            "route redirect limit ({MAX_ROUTE_REDIRECTS}) exceeded"
        )))
    }

    fn resolve_match(&self, route: &str) -> RouteMatch {
        let (path_and_query, fragment) = match route.split_once('#') {
            Some((pq, f)) if !route.starts_with('#') => (pq, Some(f.to_owned())),
            _ => (route, None),
        };
        let (path, query_str) = match path_and_query.split_once('?') {
            Some((p, q)) if !route.starts_with('#') => (p, Some(q)),
            _ => (path_and_query, None),
        };
        let query = parse_query(query_str);
        if !route.starts_with('#') {
            let input_segs = split_segments(path);
            for compiled in &self.routes {
                if let Some(params) = match_segments(&compiled.segments, &input_segs) {
                    let nested_chain = self.build_nested_chain(&compiled.pattern);
                    return RouteMatch {
                        route: route.to_owned(),
                        pattern: compiled.pattern.clone(),
                        nested_chain,
                        params,
                        query,
                        fragment,
                    };
                }
            }
        }
        RouteMatch {
            route: route.to_owned(),
            pattern: path.to_owned(),
            nested_chain: Vec::new(),
            params: BTreeMap::new(),
            query,
            fragment,
        }
    }

    fn build_nested_chain(&self, leaf_pattern: &str) -> Vec<String> {
        let mut chain = Vec::new();
        let mut cur = Some(leaf_pattern.to_owned());
        for _ in 0..=MAX_ROUTE_DEPTH {
            let Some(pat) = cur else {
                break;
            };
            chain.push(pat.clone());
            cur = self
                .routes
                .iter()
                .find(|r| r.pattern == pat)
                .and_then(|r| r.parent.clone());
        }
        chain.reverse();
        chain
    }

    fn pattern_depth(&self, pattern: &str) -> usize {
        self.build_nested_chain(pattern).len()
    }
}

enum ResolvedGuard {
    Allow,
    Deny { target: String, reason: String },
    Redirect(String),
}

fn split_segments(path: &str) -> Vec<String> {
    path.trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

fn match_segments(pattern: &[String], input: &[String]) -> Option<BTreeMap<String, String>> {
    if pattern.len() != input.len() {
        return None;
    }
    let mut params = BTreeMap::new();
    for (pat, val) in pattern.iter().zip(input.iter()) {
        if let Some(key) = pat.strip_prefix(':') {
            if key.is_empty() || params.len() >= MAX_ROUTER_PARAMS {
                return None;
            }
            params.insert(key.to_owned(), val.clone());
        } else if pat != val {
            return None;
        }
    }
    Some(params)
}

fn parse_query(raw: Option<&str>) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let Some(q) = raw else {
        return map;
    };
    for pair in q.split('&') {
        if pair.is_empty() {
            continue;
        }
        match pair.split_once('=') {
            Some((k, v)) if !k.is_empty() => {
                map.insert(k.to_owned(), v.to_owned());
            }
            Some(_) => {}
            None => {
                map.insert(pair.to_owned(), String::new());
            }
        }
    }
    map
}

fn has_path_traversal(segment_list: &str) -> bool {
    for seg in segment_list.split('/') {
        let lower = seg.to_ascii_lowercase();
        if lower == ".." || lower == "%2e%2e" || lower == "%2e." || lower == ".%2e" {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    struct AuthGuard(Arc<AtomicBool>);
    impl RouteGuard for AuthGuard {
        fn check(&self, _ctx: &RouteContext) -> GuardDecision {
            if self.0.load(Ordering::Relaxed) {
                GuardDecision::Allow
            } else {
                GuardDecision::Deny {
                    reason: "unauthenticated".to_owned(),
                }
            }
        }
    }

    struct AdminGuard(Arc<AtomicBool>);
    impl RouteGuard for AdminGuard {
        fn check(&self, _ctx: &RouteContext) -> GuardDecision {
            if self.0.load(Ordering::Relaxed) {
                GuardDecision::Allow
            } else {
                GuardDecision::Redirect("/login".to_owned())
            }
        }
    }

    #[test]
    fn router_nested_stack_and_guard_dispatch() {
        let authed = Arc::new(AtomicBool::new(false));
        let is_admin = Arc::new(AtomicBool::new(false));
        let mut router = Router::new("/").unwrap();
        router
            .register_route(RouteDefinition {
                pattern: "/login".to_owned(),
                parent: None,
                guards: Vec::new(),
            })
            .unwrap();
        router
            .register_route(RouteDefinition {
                pattern: "/settings".to_owned(),
                parent: None,
                guards: vec![Arc::new(AuthGuard(Arc::clone(&authed)))],
            })
            .unwrap();
        router
            .register_route(RouteDefinition {
                pattern: "users/:id".to_owned(),
                parent: Some("/settings".to_owned()),
                guards: vec![Arc::new(AdminGuard(Arc::clone(&is_admin)))],
            })
            .unwrap();

        // Duplicate joined pattern rejected.
        assert!(
            router
                .register_route(RouteDefinition {
                    pattern: "/users/:id".to_owned(),
                    parent: Some("/settings".to_owned()),
                    guards: Vec::new(),
                })
                .is_err()
        );

        // Unauthenticated hits parent auth guard before child admin guard.
        assert_eq!(
            router.push("/settings/users/7?tab=roles#top").unwrap(),
            NavigationOutcome::GuardDenied {
                target: "/settings/users/7?tab=roles#top".to_owned(),
                reason: "unauthenticated".to_owned(),
            }
        );
        assert_eq!(router.current_route(), "/");

        // Authenticated non-admin hits child redirect to /login.
        authed.store(true, Ordering::Relaxed);
        assert_eq!(
            router.push("/settings/users/7").unwrap(),
            NavigationOutcome::Redirected {
                target: "/login".to_owned(),
                depth: 2,
            }
        );
        assert_eq!(router.current_route(), "/login");

        // Admin enters nested route with params/query/fragment.
        is_admin.store(true, Ordering::Relaxed);
        assert!(matches!(
            router.push("/settings/users/7?tab=roles#top").unwrap(),
            NavigationOutcome::Pushed { depth: 3, .. }
        ));
        let cur = router.current();
        assert_eq!(
            cur.nested_chain,
            vec!["/settings".to_owned(), "/settings/users/:id".to_owned()]
        );
        assert_eq!(cur.params.get("id").map(String::as_str), Some("7"));
        assert_eq!(cur.query.get("tab").map(String::as_str), Some("roles"));
        assert_eq!(cur.fragment.as_deref(), Some("top"));

        // Pop / handle_back runs enter guard on previous entry (/login -> Allow, /settings -> Deny if unauthed).
        assert_eq!(
            router.handle_back().unwrap(),
            NavigationOutcome::Popped {
                route: "/login".to_owned(),
                depth: 2,
            }
        );
        let _ = router.push("/settings").unwrap();
        let _ = router.push("/login").unwrap();
        authed.store(false, Ordering::Relaxed);
        assert!(matches!(
            router.pop().unwrap(),
            NavigationOutcome::GuardDenied { .. }
        ));
        assert_eq!(router.current_route(), "/login");
        authed.store(true, Ordering::Relaxed);
        assert!(matches!(
            router.pop().unwrap(),
            NavigationOutcome::Popped { depth: 3, .. }
        ));
        assert!(matches!(
            router.pop().unwrap(),
            NavigationOutcome::Popped { depth: 2, .. }
        ));
        assert!(matches!(
            router.pop().unwrap(),
            NavigationOutcome::Popped { depth: 1, .. }
        ));
        assert_eq!(router.pop().unwrap(), NavigationOutcome::NoBackEntry);

        // Cyclic redirect fails atomically without mutating stack.
        struct RedirectTo(String);
        impl RouteGuard for RedirectTo {
            fn check(&self, _ctx: &RouteContext) -> GuardDecision {
                GuardDecision::Redirect(self.0.clone())
            }
        }
        router
            .register_route(RouteDefinition {
                pattern: "/a".to_owned(),
                parent: None,
                guards: vec![Arc::new(RedirectTo("/b".to_owned()))],
            })
            .unwrap();
        router
            .register_route(RouteDefinition {
                pattern: "/b".to_owned(),
                parent: None,
                guards: vec![Arc::new(RedirectTo("/a".to_owned()))],
            })
            .unwrap();
        let before = router.to_entries();
        assert!(router.push("/a").is_err());
        assert_eq!(router.to_entries(), before);

        // Scheme allowlist + blocklist.
        router.allow_scheme("formaui").unwrap();
        for bad in [
            "https",
            "http",
            "javascript",
            "data",
            "file",
            "vbscript",
            "1bad",
        ] {
            assert!(router.allow_scheme(bad).is_err(), "scheme {bad} must fail");
        }
        assert!(matches!(
            router
                .dispatch_deep_link("formaui://settings/users/7")
                .unwrap(),
            NavigationOutcome::Pushed { .. }
        ));
        for bad in [
            "formaui://user@settings",
            "formaui://settings:8080/x",
            "formaui:///empty",
            "formaui://settings/../secret",
            "formaui://settings/%2e%2e/secret",
            "formaui://settings/%2E./secret",
            "javascript:alert(1)",
            "//evil.com",
        ] {
            assert!(
                router.dispatch_deep_link(bad).is_err(),
                "deep link {bad} must fail"
            );
        }

        // Wave 37 T3: from_entries preserves root + newest 63 tail entries and fails closed.
        let entries: Vec<String> = (0..66).map(|i| format!("/r{i}")).collect();
        let restored = Router::from_entries(entries, "/".to_owned()).unwrap();
        let got = restored.to_entries();
        assert_eq!(got.len(), MAX_ROUTE_STACK_DEPTH);
        assert_eq!(got[0], "/r0");
        assert_eq!(got[1], "/r3");
        assert_eq!(got[63], "/r65");
        assert!(
            Router::from_entries(vec!["/ok".to_owned(), "//evil".to_owned()], "/".to_owned())
                .is_err()
        );

        // Workbench hash route preserved verbatim.
        assert_eq!(
            normalize_route("#case=buttons-variants&k.label=Save").unwrap(),
            "#case=buttons-variants&k.label=Save"
        );
    }
}
