//! 用例只声明控件和状态，平台选择由宿主负责。

use forma_design::Colors;
use forma_rust_dsl::prelude::*;

pub(super) fn story(
    name: &str,
    label: &str,
    alternate: bool,
    colors: Colors,
) -> Result<View, FormaError> {
    let action = || {
        let button = Button::new(label);
        if alternate {
            button.fill(colors.danger).destructive()
        } else {
            button
        }
    };
    Ok(match name {
        "Button" => action().into(),
        "Checkbox" => Checkbox::new(label).checked(alternate).into(),
        "Radio" => Radio::new(label).checked(alternate).into(),
        "Toggle" => Toggle::new(label).checked(alternate).into(),
        // 部分设计包的画布与表面同色，空输入框也需要可辨识的边界。
        "Input" => Element::column(0.0)
            .padding(2.0)
            .fill(colors.border)
            .push(Input::new("Project", if alternate { "" } else { label }).fill(colors.surface))
            .into(),
        "Dialog" => Element::new(Role::Dialog, "Release")
            .width(268.0)
            .padding(20.0)
            .with_gap(12.0)
            .fill(colors.surface)
            .push(
                Text::title(if alternate {
                    "Delete draft?"
                } else {
                    "Share preview?"
                })
                .color(colors.text),
            )
            .push(Text::new("Forma Studio   /   v1.2").color(colors.text_muted))
            .push(action())
            .into(),
        _ => {
            return Err(FormaError::InvalidOperation {
                reason: format!("Unknown case {name}"),
            });
        }
    })
}
