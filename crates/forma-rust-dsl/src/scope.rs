//! 反应原语作用域:包装 kernel 的 `Owner`/`ReactiveContext`。
//!
//! 语义与 Forma-TS 的 `signal`/`computed`/`effect` 同构:写入标脏、读取拉取、
//! 派生值 glitch-free(§4.2);DSL 侧只把 `<T, F>` 泛型收窄为可存值类型。

use forma_kernel::{Effect, FormaError, Memo, Owner, ReactiveContext, ReactiveGraph, Signal};

/// 视图级反应作用域:`Scope::new(&graph)` 即建一棵独立 Owner 树。
pub struct Scope<'g> {
    owner: Owner,
    context: ReactiveContext,
    graph: &'g ReactiveGraph,
}

impl<'g> Scope<'g> {
    /// 新建作用域(持有独立 Owner;drop 不自动回收,M2 提供 `dispose`)。
    #[must_use]
    pub fn new(graph: &'g ReactiveGraph) -> Self {
        Self {
            owner: graph.owner(),
            context: graph.context(),
            graph,
        }
    }

    /// 反应上下文(闭包内读句柄时传给 kernel API)。
    #[must_use]
    pub fn context(&self) -> &ReactiveContext {
        &self.context
    }

    /// 新建源 Signal(React `signal(initial)` 的同构)。`PartialEq` 判变,
    /// 等值写入不触发下游。
    pub fn signal<T>(&self, initial: T) -> Result<Binding<T>, FormaError>
    where
        T: PartialEq + Clone + 'static,
    {
        Ok(Binding {
            signal: self.owner.signal(initial)?,
            context: self.context.clone(),
        })
    }

    /// 新建派生值(`computed(fn)` 的同构;首次读取才计算,上游变脏时按版本剪枝)。
    pub fn computed<T, F>(&self, compute: F) -> Result<MemoBinding<T>, FormaError>
    where
        T: PartialEq + Clone + 'static,
        F: FnMut(&ReactiveContext) -> Result<T, FormaError> + 'static,
    {
        Ok(MemoBinding {
            memo: self.owner.memo(compute)?,
            context: self.context.clone(),
        })
    }

    /// 新建副作用(`effect(fn)` 的同构;创建即脏,由 `flush` 在 P1 运行)。
    pub fn effect<F>(&self, run: F) -> Result<Effect, FormaError>
    where
        F: FnMut(&ReactiveContext) -> Result<(), FormaError> + 'static,
    {
        let effect = self.owner.effect(run)?;
        // 与 TS 宿主一致:effect 首运行由显式 flush 承担(引擎 P1 相位)。
        Ok(effect)
    }

    /// P1 冲刷(把当前所有脏 Effect 拉到稳定;引擎每帧调用同一入口)。
    pub fn flush(&self) -> Result<(), FormaError> {
        self.graph.flush()
    }
}

/// 源 Signal 的易用句柄(内嵌上下文,`get()` 免传参;自动记录依赖边)。
pub struct Binding<T> {
    signal: Signal<T>,
    context: ReactiveContext,
}

impl<T> Clone for Binding<T> {
    fn clone(&self) -> Self {
        Self {
            signal: self.signal.clone(),
            context: self.context.clone(),
        }
    }
}

impl<T> Binding<T>
where
    T: Clone + 'static,
{
    /// 读值。
    pub fn get(&self) -> Result<T, FormaError> {
        self.signal.get(&self.context)
    }

    /// 写值;返回是否真的变化(`PartialEq` 判变)。
    pub fn set(&self, value: T) -> Result<bool, FormaError> {
        self.signal.set(value)
    }

    /// 就地更新(读-改-写,一次判变)。
    pub fn update(&self, f: impl FnOnce(&mut T)) -> Result<bool, FormaError> {
        let mut value = self.get()?;
        f(&mut value);
        self.set(value)
    }
}

/// 派生值的易用句柄(内嵌上下文,`get()` 按需拉取并缓存版本)。
pub struct MemoBinding<T> {
    memo: Memo<T>,
    context: ReactiveContext,
}

impl<T> MemoBinding<T>
where
    T: Clone + 'static,
{
    /// 读派生值(上游脏则先重算)。
    pub fn get(&self) -> Result<T, FormaError> {
        self.memo.get(&self.context)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use core::cell::Cell;
    use std::rc::Rc;

    use super::*;

    #[test]
    fn signal_binding_round_trips_value() {
        let graph = ReactiveGraph::new();
        let scope = Scope::new(&graph);
        let count = scope.signal(0u32).unwrap();
        assert_eq!(count.get().unwrap(), 0);
        assert!(count.set(7).unwrap());
        assert_eq!(count.get().unwrap(), 7);
        assert!(!count.set(7).unwrap(), "等值写入不应判变");
    }

    #[test]
    fn computed_pulls_latest_signal_value() {
        let graph = ReactiveGraph::new();
        let scope = Scope::new(&graph);
        let base = scope.signal(2u32).unwrap();
        let base_in = base.clone();
        let double = scope.computed(move |_ctx| Ok(base_in.get()? * 2)).unwrap();
        assert_eq!(double.get().unwrap(), 4);
        base.set(5).unwrap();
        assert_eq!(double.get().unwrap(), 10);
    }

    #[test]
    fn effect_runs_once_per_flush_after_change() {
        let graph = ReactiveGraph::new();
        let scope = Scope::new(&graph);
        let base = Rc::new(scope.signal(0u32).unwrap());
        let runs = Rc::new(Cell::new(0u32));
        let runs_in = Rc::clone(&runs);
        let base_in = Rc::clone(&base);
        scope
            .effect(move |_ctx| {
                let _ = base_in.get()?;
                runs_in.set(runs_in.get() + 1);
                Ok(())
            })
            .unwrap();
        scope.flush().unwrap();
        assert_eq!(runs.get(), 1, "flush 后 effect 首运行一次");
        base.set(1).unwrap();
        scope.flush().unwrap();
        assert_eq!(runs.get(), 2, "变化后仅再运行一次");
        scope.flush().unwrap();
        assert_eq!(runs.get(), 2, "无变化不重跑");
    }
}
