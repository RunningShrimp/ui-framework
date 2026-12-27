//! 无头路由栈状态机([`RouterState`], `no_std + alloc`, 零外部依赖)。

use alloc::collections::BTreeMap;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

/// 单条路由栈项(规范化路径 + 键有序参数表)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteEntry {
    /// 路径(如 `"/settings/profile"`)。
    pub path: String,
    /// 查询/路由参数。
    pub params: BTreeMap<String, String>,
}

/// 跨端无头路由栈状态机(支持压栈、替换、弹栈守卫与 hash 深链编解码)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouterState {
    stack: Vec<RouteEntry>,
}

impl RouterState {
    /// 以根路径创建路由栈(至少保留 1 项)。
    #[must_use]
    pub fn new(initial_path: impl Into<String>) -> Self {
        Self {
            stack: vec![RouteEntry {
                path: normalize_path(&initial_path.into()),
                params: BTreeMap::new(),
            }],
        }
    }

    /// 返回当前栈顶路由。
    #[must_use]
    pub fn current(&self) -> &RouteEntry {
        &self.stack[self.stack.len() - 1]
    }

    /// 当前路由栈深度(`>= 1`)。
    #[must_use]
    pub fn depth(&self) -> usize {
        self.stack.len()
    }

    /// 是否允许弹栈(根路由不可弹出)。
    #[must_use]
    pub fn can_pop(&self) -> bool {
        self.stack.len() > 1
    }

    /// 压入新路由。
    pub fn push(&mut self, path: impl Into<String>, params: BTreeMap<String, String>) {
        self.stack.push(RouteEntry {
            path: normalize_path(&path.into()),
            params,
        });
    }

    /// 替换当前栈顶路由(不增加深度)。
    pub fn replace(&mut self, path: impl Into<String>, params: BTreeMap<String, String>) {
        if let Some(top) = self.stack.last_mut() {
            *top = RouteEntry {
                path: normalize_path(&path.into()),
                params,
            };
        }
    }

    /// 弹出栈顶路由;仅剩根路由时返回 `None`。
    pub fn pop(&mut self) -> Option<RouteEntry> {
        if self.stack.len() <= 1 {
            return None;
        }
        self.stack.pop()
    }

    /// 解析带可选 `#` 前缀与 `?k=v&...` 查询串的深链 URL。
    #[must_use]
    pub fn parse_url(raw: &str) -> RouteEntry {
        let stripped = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
        let (path_part, query_part) = match stripped.split_once('?') {
            Some((p, q)) => (p, Some(q)),
            None => (stripped, None),
        };
        let mut params = BTreeMap::new();
        if let Some(query) = query_part {
            for pair in query.split('&') {
                if pair.is_empty() {
                    continue;
                }
                if let Some((k, v)) = pair.split_once('=') {
                    if !k.is_empty() {
                        params.insert(k.to_string(), v.to_string());
                    }
                } else {
                    params.insert(pair.to_string(), String::new());
                }
            }
        }
        RouteEntry {
            path: normalize_path(path_part),
            params,
        }
    }

    /// 将当前栈顶路由编码为确定性 hash 深链(`#<path>?<sorted_params>`)。
    #[must_use]
    pub fn to_hash_url(&self) -> String {
        let cur = self.current();
        let mut out = String::from("#");
        out.push_str(&cur.path);
        if !cur.params.is_empty() {
            out.push('?');
            for (idx, (k, v)) in cur.params.iter().enumerate() {
                if idx > 0 {
                    out.push('&');
                }
                out.push_str(k);
                out.push('=');
                out.push_str(v);
            }
        }
        out
    }
}

fn normalize_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::from("/");
    }
    if trimmed.starts_with('/') {
        trimmed.to_string()
    } else {
        let mut s = String::from("/");
        s.push_str(trimmed);
        s
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn router_state_manages_stack_root_guard_and_hash_round_trip() {
        let mut router = RouterState::new("home");
        assert_eq!(router.current().path, "/home");
        assert!(!router.can_pop());
        assert_eq!(router.pop(), None);

        let entry = RouterState::parse_url("#/docs/api?tab=tokens&page=2");
        assert_eq!(entry.path, "/docs/api");
        assert_eq!(entry.params.get("tab").map(String::as_str), Some("tokens"));
        assert_eq!(entry.params.get("page").map(String::as_str), Some("2"));

        router.push(entry.path.clone(), entry.params.clone());
        assert_eq!(router.depth(), 2);
        assert!(router.can_pop());
        assert_eq!(router.to_hash_url(), "#/docs/api?page=2&tab=tokens");

        router.replace("/settings", BTreeMap::new());
        assert_eq!(router.depth(), 2);
        assert_eq!(router.current().path, "/settings");

        let popped = router.pop().unwrap();
        assert_eq!(popped.path, "/settings");
        assert_eq!(router.current().path, "/home");
    }
}
