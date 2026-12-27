//! 运行时设计语言包注册表(`DlpRegistry`, SPEC-03-R3.2)。
//!
//! 预装全部内置 `PackSpec`,支持第三方通过 `register(Arc<dyn DesignLanguagePack>)`
//! 或 W3C DTCG 2025.10 JSON (`register_dtcg_json`) 运行时热插拔;未知 ID 显式返回
//! `Err(FormaError::InvalidOperation { .. })`,绝不静默回退 `DefaultPack`。

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec::Vec;

use forma_kernel::{DesignLanguagePack, FormaError};

use crate::dlp::{PackSpec, builtin_specs};
use crate::dtcg::load_dtcg_json;
use crate::style::StylePackage;

/// 运行时设计语言包与样式包注册表(SPEC-03-R3.2)。
#[derive(Default)]
pub struct DlpRegistry {
    packs: BTreeMap<String, Arc<dyn DesignLanguagePack>>,
    styles: BTreeMap<String, Arc<dyn StylePackage>>,
    aliases: BTreeMap<String, String>,
}

impl core::fmt::Debug for DlpRegistry {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let ids: Vec<&str> = self.packs.keys().map(String::as_str).collect();
        f.debug_struct("DlpRegistry").field("ids", &ids).finish()
    }
}

impl DlpRegistry {
    /// 创建预装全部内置平台/语义包的注册表。
    #[must_use]
    pub fn with_builtins() -> Self {
        let mut registry = Self::default();
        for spec in builtin_specs().iter() {
            let arc: Arc<PackSpec> = Arc::new(spec.clone());
            let canonical = spec.id.clone();
            for alias in &spec.aliases {
                registry.aliases.insert(alias.clone(), canonical.clone());
            }
            registry.packs.insert(
                canonical.clone(),
                arc.clone() as Arc<dyn DesignLanguagePack>,
            );
            registry
                .styles
                .insert(canonical, arc as Arc<dyn StylePackage>);
        }
        registry
    }

    /// 注册任意第三方 `DesignLanguagePack`(同名覆盖)。
    pub fn register(&mut self, pack: Arc<dyn DesignLanguagePack>) {
        let id = pack.id();
        self.packs.insert(id, pack);
    }

    /// 注册完整第三方 `StylePackage`(同时注册为 `DesignLanguagePack`)。
    pub fn register_style(&mut self, style: Arc<dyn StylePackage>) {
        let id = style.id();
        let pack_ref: Arc<dyn DesignLanguagePack> = style.clone();
        self.styles.insert(id.clone(), style);
        self.packs.insert(id, pack_ref);
    }

    /// 从 W3C DTCG 2025.10 JSON 解析并注册 `PackSpec`,返回规范包 ID。
    ///
    /// # Errors
    ///
    /// JSON 语法错误或必需令牌不合法时返回 [`FormaError::InvalidOperation`]。
    pub fn register_dtcg_json(&mut self, json: &str) -> Result<String, FormaError> {
        let spec = load_dtcg_json(json)?;
        let id = spec.id.clone();
        let arc: Arc<PackSpec> = Arc::new(spec);
        self.register_style(arc);
        Ok(id)
    }

    /// 为已有包 ID 添加别名。
    pub fn add_alias(&mut self, alias: impl Into<String>, canonical: impl Into<String>) {
        self.aliases.insert(alias.into(), canonical.into());
    }

    /// 解析规范 ID(经别名表展开)。
    #[must_use]
    pub fn canonical_id(&self, id: &str) -> String {
        self.aliases
            .get(id)
            .cloned()
            .unwrap_or_else(|| id.to_string())
    }

    /// 解析设计语言包;未知 ID 返回显式 `Err`,绝不静默回退。
    ///
    /// # Errors
    ///
    /// 未注册 ID 返回 [`FormaError::InvalidOperation`]。
    pub fn resolve(&self, id: &str) -> Result<Arc<dyn DesignLanguagePack>, FormaError> {
        let key = self.canonical_id(id);
        self.packs
            .get(&key)
            .cloned()
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: format!("unknown DLP pack `{id}`"),
            })
    }

    /// 解析完整样式包;未知 ID 或仅注册 `DesignLanguagePack` 时返回显式 `Err`。
    ///
    /// # Errors
    ///
    /// 未注册或无 `StylePackage` 实现时返回 [`FormaError::InvalidOperation`]。
    pub fn resolve_style(&self, id: &str) -> Result<Arc<dyn StylePackage>, FormaError> {
        let key = self.canonical_id(id);
        self.styles
            .get(&key)
            .cloned()
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: format!("unknown style package `{id}`"),
            })
    }

    /// 是否已注册该 ID(含别名)。
    #[must_use]
    pub fn contains(&self, id: &str) -> bool {
        let key = self.canonical_id(id);
        self.packs.contains_key(&key)
    }

    /// 列出全部已注册的规范包 ID(字典序)。
    #[must_use]
    pub fn ids(&self) -> Vec<String> {
        self.packs.keys().cloned().collect()
    }
}
