//! Self-describing component metadata contract (`SPEC-V2-05-R5`).
//!
//! Lives in `forma-design` (L2, `no_std + alloc`, zero external dependencies).
//! Uses `&'static` slices so [`ComponentMeta`] is `Copy`, zero-allocation, and
//! keeps the public API free of borrowed return lifetimes.

use forma_kernel::Role;

/// Controllable property descriptor for Workbench knobs, docs, and `llms-api.md`.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct PropMeta {
    /// Property identifier.
    pub name: &'static str,
    /// Value domain kind.
    pub kind: PropKind,
    /// Default value formatted for documentation and controls.
    pub default_repr: &'static str,
    /// Short human-readable summary.
    pub summary: &'static str,
}

/// Value domain of a [`PropMeta`] entry.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum PropKind {
    /// Boolean flag.
    Bool,
    /// Integer value.
    Int,
    /// Floating-point value.
    Float,
    /// UTF-8 string value.
    String,
    /// Color token or RGBA value.
    Color,
    /// Closed set of named enum variants.
    Enum(&'static [&'static str]),
}

/// Named composition slot metadata (aligned with `SPEC-V2-03` `Slot`).
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct SlotMeta {
    /// Slot name.
    pub name: &'static str,
    /// Whether callers must supply this slot.
    pub required: bool,
    /// Description of accepted child views or types.
    pub accepts: &'static str,
}

/// Styleable internal anatomy part (aligned with `SPEC-V2-03` `PartId`).
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct PartMeta {
    /// Canonical lowercase part identifier.
    pub id: &'static str,
    /// Short description of the anatomy part.
    pub summary: &'static str,
}

/// Deterministic behavior probe executed by Workbench and `forma test --matrix-dlp`.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct BehaviorProbeMeta {
    /// Probe identifier.
    pub id: &'static str,
    /// Input trigger expression (e.g. `"key:Enter"`).
    pub trigger: &'static str,
    /// Expected post-trigger state assertion.
    pub expected_state: &'static str,
}

/// Minimal self-describing component contract.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct ComponentMeta {
    /// Canonical lowercase id (e.g. `"button"`, `"data-table"`, `"crud-table"`).
    pub id: &'static str,
    /// Ecosystem tier (`1` = headless FSM, `2` = core widget, `3` = recipe).
    pub tier: u8,
    /// Category label (e.g. `"Actions"`, `"Data"`, `"AI"`).
    pub category: &'static str,
    /// Primary accessibility role (`forma_kernel::Role`).
    pub role: Role,
    /// Short one-line summary for Workbench tree and `llms-api.md`.
    pub summary: &'static str,
    /// Controllable states/props (automatically drives Workbench knobs).
    pub props: &'static [PropMeta],
    /// Named composition slots (`SPEC-V2-03`).
    pub slots: &'static [SlotMeta],
    /// Styleable parts (`SPEC-V2-03` `PartId`).
    pub parts: &'static [PartMeta],
    /// Verifiable interactive probes.
    pub probes: &'static [BehaviorProbeMeta],
    /// Canonical usage snippet rendered in Code tab and `SKILL.md`.
    pub snippet: &'static str,
}

#[cfg(test)]
mod tests {
    use super::*;
    use forma_kernel::Role;

    const META: ComponentMeta = ComponentMeta {
        id: "select",
        tier: 2,
        category: "Inputs",
        role: Role::ComboBox,
        summary: "Dropdown selection control",
        props: &[PropMeta {
            name: "disabled",
            kind: PropKind::Bool,
            default_repr: "false",
            summary: "Disables interaction",
        }],
        slots: &[SlotMeta {
            name: "leading",
            required: false,
            accepts: "Icon | View",
        }],
        parts: &[PartMeta {
            id: "trigger",
            summary: "Interactive button opening popup",
        }],
        probes: &[BehaviorProbeMeta {
            id: "open-on-enter",
            trigger: "key:Enter",
            expected_state: "expanded=true",
        }],
        snippet: "Select::new(options)",
    };

    #[test]
    fn component_meta_is_const_copy_and_no_alloc() {
        let copied = META;
        assert_eq!(copied, META);
        assert_eq!(copied.id, "select");
        assert_eq!(copied.tier, 2);
        assert_eq!(copied.role, Role::ComboBox);
        assert_eq!(copied.props.len(), 1);
        assert_eq!(copied.props[0].kind, PropKind::Bool);
        assert_eq!(copied.slots[0].name, "leading");
        assert_eq!(copied.parts[0].id, "trigger");
        assert_eq!(copied.probes[0].id, "open-on-enter");
    }
}
