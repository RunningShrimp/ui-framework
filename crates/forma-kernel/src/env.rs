//! 类型化环境作用域与内置环境键(Wave 11A L0 基元)。
//!
//! 沿 [`Owner`] 父链按词法作用域提供/派生/读取响应式环境值;
//! 仅依赖 `core` + `alloc`,零外部依赖;句柄按 ADR-013 为 `Clone` 非 `Copy`。

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use core::any::{Any, TypeId};
use core::marker::PhantomData;

use crate::error::FormaError;
use crate::extension::{COLOR_ROLE_COUNT, ResolvedTokenSet};
use crate::reactive::{Memo, Owner, ReactiveContext, Signal};

/// 环境键标识:按 `(TypeId, &'static str)` 值比较,跨独立字符串字面量保持一致。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct EnvKeyId {
    type_id: TypeId,
    name: &'static str,
}

/// 绑定值类型、静态名称与默认构造函数的环境键。
pub struct EnvKey<T: Clone + PartialEq + 'static> {
    name: &'static str,
    default_fn: fn() -> T,
    // 使用 `fn() -> T` 避免为静态键引入不必要的 `T: Send/Sync` 约束。
    _marker: PhantomData<fn() -> T>,
}

impl<T: Clone + PartialEq + 'static> EnvKey<T> {
    /// 编译期构造命名环境键。
    #[must_use]
    pub const fn new(name: &'static str, default_fn: fn() -> T) -> Self {
        Self {
            name,
            default_fn,
            _marker: PhantomData,
        }
    }

    /// 返回键名称。
    #[must_use]
    pub const fn name(&self) -> &'static str {
        self.name
    }

    /// 构造该键的默认值(作用域链未提供时回退)。
    #[must_use]
    pub fn default_value(&self) -> T {
        (self.default_fn)()
    }

    /// 返回值类型的 [`TypeId`]。
    #[must_use]
    pub fn type_id(&self) -> TypeId {
        TypeId::of::<T>()
    }

    /// 返回按 `(TypeId, &'static str)` 值比较的 [`EnvKeyId`]。
    #[must_use]
    pub fn id(&self) -> EnvKeyId {
        EnvKeyId {
            type_id: TypeId::of::<T>(),
            name: self.name,
        }
    }
}

/// 界面密度语义枚举(内置环境键 [`ENV_DENSITY`] 的值类型)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Default)]
pub enum Density {
    /// 紧凑密度。
    Compact,
    /// 舒适密度(默认值)。
    #[default]
    Comfortable,
    /// 宽松密度。
    Spacious,
}

pub(crate) enum EnvSlot {
    Signal(Box<dyn Any>),
    Memo(Box<dyn Any>),
}

/// 绑定到某个 [`Owner`] 的环境作用域句柄(ADR-013:`Clone` 非 `Copy`)。
#[derive(Clone)]
pub struct EnvironmentScope {
    owner: Owner,
}

impl EnvironmentScope {
    pub(crate) fn new(owner: Owner) -> Self {
        Self { owner }
    }

    /// 在当前作用域提供一个可写 [`Signal<T>`] 环境值。
    ///
    /// 若作用域已释放返回 `Err(FormaError::Disposed)`;若本作用域已注册同键
    /// 返回 `Err(FormaError::InvalidOperation { .. })`。
    pub fn provide<T: Clone + PartialEq + 'static>(
        &self,
        key: &EnvKey<T>,
        value: T,
    ) -> Result<Signal<T>, FormaError> {
        if self.owner.is_disposed() {
            return Err(FormaError::Disposed);
        }
        let id = key.id();
        if self.owner.core.env_slots.borrow().contains_key(&id) {
            return Err(FormaError::InvalidOperation {
                reason: format!(
                    "environment key '{}' already provided in this scope",
                    key.name()
                ),
            });
        }
        let sig = self.owner.signal(value)?;
        self.owner
            .core
            .env_slots
            .borrow_mut()
            .insert(id, EnvSlot::Signal(Box::new(sig.clone())));
        Ok(sig)
    }

    /// 在当前作用域提供一个只读派生 [`Memo<T>`] 环境值。
    ///
    /// 若作用域已释放返回 `Err(FormaError::Disposed)`;若本作用域已注册同键
    /// 返回 `Err(FormaError::InvalidOperation { .. })`。
    pub fn provide_derived<T, F>(&self, key: &EnvKey<T>, compute: F) -> Result<Memo<T>, FormaError>
    where
        T: Clone + PartialEq + 'static,
        F: FnMut(&ReactiveContext) -> Result<T, FormaError> + 'static,
    {
        if self.owner.is_disposed() {
            return Err(FormaError::Disposed);
        }
        let id = key.id();
        if self.owner.core.env_slots.borrow().contains_key(&id) {
            return Err(FormaError::InvalidOperation {
                reason: format!(
                    "environment key '{}' already provided in this scope",
                    key.name()
                ),
            });
        }
        let memo = self.owner.memo(compute)?;
        self.owner
            .core
            .env_slots
            .borrow_mut()
            .insert(id, EnvSlot::Memo(Box::new(memo.clone())));
        Ok(memo)
    }

    /// 沿父链查找并读取环境值;若在 `ctx` 对应的响应式闭包中调用则自动建立依赖边。
    ///
    /// 任一被访问的祖先已释放或 `Weak` 升级失败时返回 `Err(FormaError::Disposed)`;
    /// 到达根仍未找到槽位时返回 `key.default_value()`。
    pub fn get<T: Clone + PartialEq + 'static>(
        &self,
        ctx: &ReactiveContext,
        key: &EnvKey<T>,
    ) -> Result<T, FormaError> {
        if self.owner.is_disposed() {
            return Err(FormaError::Disposed);
        }
        let id = key.id();
        let mut current = self.owner.core.clone();
        loop {
            if current.disposed.get() {
                return Err(FormaError::Disposed);
            }
            // 先克隆出句柄并结束 RefCell 借用,防止 provide_derived 重入读取同作用域时 panic。
            enum Found<T> {
                Signal(Signal<T>),
                Memo(Memo<T>),
                TypeMismatch,
                Missing,
            }
            let found = {
                let slots = current.env_slots.borrow();
                match slots.get(&id) {
                    Some(EnvSlot::Signal(boxed)) => match boxed.downcast_ref::<Signal<T>>() {
                        Some(sig) => Found::Signal(sig.clone()),
                        None => Found::TypeMismatch,
                    },
                    Some(EnvSlot::Memo(boxed)) => match boxed.downcast_ref::<Memo<T>>() {
                        Some(memo) => Found::Memo(memo.clone()),
                        None => Found::TypeMismatch,
                    },
                    None => Found::Missing,
                }
            };
            match found {
                Found::Signal(sig) => return sig.get(ctx),
                Found::Memo(memo) => return memo.get(ctx),
                Found::TypeMismatch => return Err(FormaError::ReactiveComputeFailed),
                Found::Missing => {}
            }
            let next = match &current.parent {
                Some(weak) => weak.upgrade().ok_or(FormaError::Disposed)?,
                None => return Ok(key.default_value()),
            };
            current = next;
        }
    }

    /// 沿父链查找最近的可写 [`Signal<T>`] 槽位。
    ///
    /// 若任一被访问作用域已释放、未找到或被 [`Memo`] 遮蔽则返回 `None`。
    #[must_use]
    pub fn lookup_signal<T: Clone + PartialEq + 'static>(
        &self,
        key: &EnvKey<T>,
    ) -> Option<Signal<T>> {
        let id = key.id();
        let mut current = self.owner.core.clone();
        loop {
            if current.disposed.get() {
                return None;
            }
            {
                let slots = current.env_slots.borrow();
                match slots.get(&id) {
                    Some(EnvSlot::Signal(boxed)) => {
                        return boxed.downcast_ref::<Signal<T>>().cloned();
                    }
                    Some(EnvSlot::Memo(_)) => return None,
                    None => {}
                }
            }
            current = current.parent.as_ref()?.upgrade()?;
        }
    }

    /// 派生一个子作用域(底层创建子 [`Owner`],父释放时级联释放)。
    pub fn child(&self) -> Result<EnvironmentScope, FormaError> {
        Ok(self.owner.child()?.env())
    }
}

fn default_resolved_tokens() -> ResolvedTokenSet {
    ResolvedTokenSet::from_colors([[0, 0, 0, 255]; COLOR_ROLE_COUNT])
}

fn default_disabled() -> bool {
    false
}

fn default_locale() -> String {
    String::from("en-US")
}

fn default_density() -> Density {
    Density::Comfortable
}

/// 内置环境键:已解析的语义设计令牌集。
pub static ENV_RESOLVED_TOKENS: EnvKey<ResolvedTokenSet> =
    EnvKey::new("forma.env.resolved_tokens", default_resolved_tokens);

/// 内置环境键:禁用态传播标志。
pub static ENV_DISABLED: EnvKey<bool> = EnvKey::new("forma.env.disabled", default_disabled);

/// 内置环境键:当前区域设置(BCP 47,默认 `"en-US"`)。
pub static ENV_LOCALE: EnvKey<String> = EnvKey::new("forma.env.locale", default_locale);

/// 内置环境键:界面密度语义(默认 [`Density::Comfortable`])。
pub static ENV_DENSITY: EnvKey<Density> = EnvKey::new("forma.env.density", default_density);

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::reactive::ReactiveGraph;

    #[test]
    fn env_scope_propagates_reactively_and_middle_dispose_returns_disposed() {
        let g = ReactiveGraph::new();
        let root = g.owner();
        let mid = root.child().unwrap();
        let leaf = mid.child().unwrap();
        let density = root
            .env()
            .provide(&ENV_DENSITY, Density::Comfortable)
            .unwrap();
        let _mid_disabled = mid.env().provide(&ENV_DISABLED, true).unwrap();
        let observed = root
            .memo({
                let leaf_env = leaf.env();
                move |ctx| leaf_env.get(ctx, &ENV_DENSITY)
            })
            .unwrap();
        assert_eq!(observed.get(&g.context()).unwrap(), Density::Comfortable);
        assert!(leaf.env().get(&g.context(), &ENV_DISABLED).unwrap());
        density.set(Density::Compact).unwrap();
        assert_eq!(observed.get(&g.context()).unwrap(), Density::Compact);
        mid.dispose().unwrap();
        assert_eq!(
            mid.env().get(&g.context(), &ENV_DISABLED),
            Err(FormaError::Disposed)
        );
        assert_eq!(
            leaf.env().get(&g.context(), &ENV_DENSITY),
            Err(FormaError::Disposed)
        );
    }

    #[test]
    fn env_key_id_matches_by_string_value_across_distinct_literals() {
        let k1: EnvKey<u32> = EnvKey::new("app.tenant", || 0);
        let leaked: &'static str =
            alloc::boxed::Box::leak(alloc::string::String::from("app.tenant").into_boxed_str());
        let k2: EnvKey<u32> = EnvKey::new(leaked, || 99);
        assert_ne!(k1.name().as_ptr(), k2.name().as_ptr());
        assert_eq!(k1.id(), k2.id());
        let g = ReactiveGraph::new();
        let env = g.owner().env();
        env.provide(&k1, 42).unwrap();
        assert_eq!(env.get(&g.context(), &k2).unwrap(), 42);
    }

    #[test]
    fn env_scope_provide_derived_and_lookup_signal_work() {
        let g = ReactiveGraph::new();
        let env = g.owner().env();
        let base = env.provide(&ENV_DENSITY, Density::Compact).unwrap();
        let disabled_memo = env
            .provide_derived(&ENV_DISABLED, {
                let env = env.clone();
                move |ctx| Ok(env.get(ctx, &ENV_DENSITY)? == Density::Compact)
            })
            .unwrap();
        assert!(disabled_memo.get(&g.context()).unwrap());
        assert!(env.lookup_signal(&ENV_DENSITY).is_some());
        assert!(env.lookup_signal(&ENV_DISABLED).is_none());
        base.set(Density::Spacious).unwrap();
        assert!(!env.get(&g.context(), &ENV_DISABLED).unwrap());
    }

    #[test]
    fn env_scope_rejects_duplicate_keys_and_shadows_in_child() {
        let g = ReactiveGraph::new();
        let root_env = g.owner().env();
        let child_env = root_env.child().unwrap();

        assert_eq!(root_env.get(&g.context(), &ENV_LOCALE).unwrap(), "en-US");
        assert!(!root_env.get(&g.context(), &ENV_DISABLED).unwrap());
        assert_eq!(
            root_env.get(&g.context(), &ENV_DENSITY).unwrap(),
            Density::Comfortable
        );
        assert_eq!(
            root_env.get(&g.context(), &ENV_RESOLVED_TOKENS).unwrap(),
            ResolvedTokenSet::from_colors([[0, 0, 0, 255]; COLOR_ROLE_COUNT])
        );

        let root_sig = root_env.provide(&ENV_DISABLED, false).unwrap();
        assert!(matches!(
            root_env.provide(&ENV_DISABLED, true),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            root_env.provide_derived(&ENV_DISABLED, |_| Ok(true)),
            Err(FormaError::InvalidOperation { .. })
        ));

        child_env
            .provide_derived(&ENV_DISABLED, |_| Ok(true))
            .unwrap();
        assert!(!root_env.get(&g.context(), &ENV_DISABLED).unwrap());
        assert!(child_env.get(&g.context(), &ENV_DISABLED).unwrap());
        assert!(root_env.lookup_signal(&ENV_DISABLED).is_some());
        assert!(child_env.lookup_signal(&ENV_DISABLED).is_none());
        root_sig.set(true).unwrap();
        assert!(root_env.get(&g.context(), &ENV_DISABLED).unwrap());
    }
}
