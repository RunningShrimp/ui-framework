//! Forma-TS 运行时 M1(QuickJS 嵌入式宿主;Bootstrap 层,ADR-001 §3/ADR-004)。
//!
//! 提供 Forma-TS 组件脚本的最小执行面:宿主函数把 JS 侧组件树操作
//! 映射到内核保留树 + 布局样式 + 文本载荷,`render()` 驱动 P0–P7
//! 单帧闭环并回读像素。M1 不含 JS 信号桥(AX-M4 由引擎 `tick_with_inputs`
//! 承担),宿主 API 见 [`bridge`] 模块文档。

pub mod bridge;

pub use bridge::{BridgeState, MAX_JS_NODES, TsRuntime};

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn quickjs_embeds_and_evaluates_arithmetic() {
        let runtime = TsRuntime::new(64, 48);
        runtime
            .eval("if (1 + 1 !== 2) throw new Error('math broke');")
            .unwrap();
    }

    #[test]
    fn js_builds_tree_and_renders_without_platform_window() {
        let runtime = TsRuntime::new(120, 90);
        runtime
            .eval(
                r#"
                const root = forma.createNode("view", '{"width":120,"height":90,"background":0}');
                if (root < 0) throw new Error(forma.lastError());
                const text = forma.createNode("text", '{"role":"body","color":3}');
                if (text < 0) throw new Error(forma.lastError());
                forma.setText(text, "hi");
                if (forma.appendChild(root, text) < 0) throw new Error(forma.lastError());
                if (forma.finish(root) < 0) throw new Error(forma.lastError());
                "#,
            )
            .unwrap();
        let pixels = runtime.render().unwrap();
        assert_eq!(pixels.width, 120);
        assert_eq!(pixels.height, 90);
        assert_eq!(pixels.rgba.len(), 120 * 90 * 4);
        let opaque = pixels
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[3] == 255)
            .count();
        assert!(opaque > 0, "rendered frame must contain opaque pixels");
    }

    #[test]
    fn script_error_surfaces_as_invalid_operation() {
        let runtime = TsRuntime::new(64, 48);
        let err = runtime.eval("throw new Error('boom');").unwrap_err();
        assert!(err.to_string().contains("boom"));
    }

    #[test]
    fn js_uses_last_error_after_bad_handle() {
        let runtime = TsRuntime::new(64, 48);
        runtime
            .eval(
                r#"
                const bad = forma.appendChild(9999, 9999);
                if (bad !== -1) throw new Error("expected -1");
                if (forma.lastError() === "") throw new Error("lastError empty");
                "#,
            )
            .unwrap();
    }
}
