//! Story catalog containing both Forma-Rust and Forma-TS use cases (`SPEC-04-R3.2`, `R3.4`).

use crate::knobs::{KnobSpec, KnobValue};

/// Frontend language implementation backing a workbench story.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum FrontendKind {
    /// Declarative Rust view rendered through `forma-rust-dsl`.
    Rust,
    /// QuickJS script rendered through `forma-runtime-ts` (live when `feature = "ts"` is enabled).
    TypeScript,
}

impl FrontendKind {
    /// Short display badge for tree labels and inspector headers.
    #[must_use]
    pub const fn badge(self) -> &'static str {
        match self {
            Self::Rust => "Rust",
            Self::TypeScript => "TS",
        }
    }
}

/// Metadata and default knobs for a single story in the workbench catalog.
#[derive(Clone, Debug, PartialEq)]
pub struct UseCaseEntry {
    /// Stable story identifier used by routing and CLI flags.
    pub id: String,
    /// Top-level folder grouping in the catalog tree.
    pub folder: String,
    /// Category label within the folder.
    pub category: String,
    /// Component name.
    pub component: String,
    /// Human-readable story title.
    pub case_name: String,
    /// Searchable tags.
    pub tags: Vec<String>,
    /// Frontend powering this story.
    pub frontend: FrontendKind,
    /// Source snippet displayed inside the Code inspector tab.
    pub source_snippet: String,
    /// Optional JS source executed by `TsRuntime` when `frontend == TypeScript`.
    pub ts_script: Option<String>,
    /// Default knob definitions exposed by the story.
    pub knobs: Vec<KnobSpec>,
}

/// Abstract story catalog contract (`SPEC-04-R3.2`).
pub trait UseCaseCatalog {
    /// Return all registered stories in deterministic order.
    fn entries(&self) -> &[UseCaseEntry];

    /// Look up a story by its stable identifier.
    fn find(&self, id: &str) -> Option<&UseCaseEntry> {
        self.entries().iter().find(|entry| entry.id == id)
    }
}

/// Built-in catalog of 12 interactive stories spanning Forma-Rust and Forma-TS.
#[derive(Clone, Debug)]
pub struct DefaultCatalog {
    entries: Vec<UseCaseEntry>,
}

impl Default for DefaultCatalog {
    fn default() -> Self {
        Self::new()
    }
}

impl DefaultCatalog {
    /// Construct the default 12-story catalog.
    #[must_use]
    pub fn new() -> Self {
        Self {
            entries: vec![
                UseCaseEntry {
                    id: String::from("buttons-variants"),
                    folder: String::from("Forma-Rust"),
                    category: String::from("Actions"),
                    component: String::from("Button"),
                    case_name: String::from("Buttons & Variants"),
                    tags: vec![
                        String::from("button"),
                        String::from("primary"),
                        String::from("destructive"),
                        String::from("intent"),
                    ],
                    frontend: FrontendKind::Rust,
                    source_snippet: String::from(
                        "Element::row(10.0)\n  .push(Button::new(label).variant(TriggerIntent::Primary))\n  .push(Button::new(\"Secondary\").variant(TriggerIntent::Secondary))\n  .push(Button::new(\"Delete\").destructive())",
                    ),
                    ts_script: None,
                    knobs: vec![
                        KnobSpec::new(
                            "label",
                            "Primary Label",
                            KnobValue::String(String::from("Save")),
                        ),
                        KnobSpec::new("disabled", "Disabled", KnobValue::Bool(false)),
                        KnobSpec::new(
                            "accent",
                            "Accent Swatch",
                            KnobValue::Color([59, 130, 246, 255]),
                        ),
                        KnobSpec::new(
                            "variant",
                            "Default Variant",
                            KnobValue::Enum {
                                index: 0,
                                options: vec![
                                    String::from("Primary"),
                                    String::from("Secondary"),
                                    String::from("Subtle"),
                                    String::from("Ghost"),
                                ],
                            },
                        ),
                    ],
                },
                UseCaseEntry {
                    id: String::from("selection-controls"),
                    folder: String::from("Forma-Rust"),
                    category: String::from("Inputs"),
                    component: String::from("Selection"),
                    case_name: String::from("Selection Controls"),
                    tags: vec![
                        String::from("checkbox"),
                        String::from("radio"),
                        String::from("switch"),
                        String::from("toggle"),
                    ],
                    frontend: FrontendKind::Rust,
                    source_snippet: String::from(
                        "Element::column(12.0)\n  .push(Checkbox::new(\"Auto-save\").checked(checked))\n  .push(Radio::new(\"Option A\").checked(selected == 0))\n  .push(Toggle::new(\"Sync Cloud\").checked(switch_on))",
                    ),
                    ts_script: None,
                    knobs: vec![
                        KnobSpec::new("checked", "Checkbox Checked", KnobValue::Bool(true)),
                        KnobSpec::new("switch_on", "Switch Enabled", KnobValue::Bool(true)),
                        KnobSpec::new("disabled", "Disabled", KnobValue::Bool(false)),
                        KnobSpec::new(
                            "radio_option",
                            "Radio Choice",
                            KnobValue::Enum {
                                index: 0,
                                options: vec![
                                    String::from("Balanced"),
                                    String::from("Performance"),
                                    String::from("Power Saver"),
                                ],
                            },
                        ),
                    ],
                },
                UseCaseEntry {
                    id: String::from("slider-and-input"),
                    folder: String::from("Forma-Rust"),
                    category: String::from("Inputs"),
                    component: String::from("Slider & Input"),
                    case_name: String::from("Slider & TextInput"),
                    tags: vec![
                        String::from("slider"),
                        String::from("input"),
                        String::from("text"),
                        String::from("search"),
                    ],
                    frontend: FrontendKind::Rust,
                    source_snippet: String::from(
                        "Element::column(12.0)\n  .push(Slider::new(\"Volume\", ratio).width(240.0))\n  .push(Input::new(\"Display Name\", value))\n  .push(SearchInput::new(\"Filter\", query))",
                    ),
                    ts_script: None,
                    knobs: vec![
                        KnobSpec::new(
                            "value",
                            "Slider Value",
                            KnobValue::Slider {
                                value: 0.62,
                                min: 0.0,
                                max: 1.0,
                                step: 0.05,
                            },
                        ),
                        KnobSpec::new(
                            "text",
                            "Input Text",
                            KnobValue::String(String::from("FormaUI Studio")),
                        ),
                        KnobSpec::new("disabled", "Disabled", KnobValue::Bool(false)),
                    ],
                },
                UseCaseEntry {
                    id: String::from("modal-dialog"),
                    folder: String::from("Forma-Rust"),
                    category: String::from("Overlays"),
                    component: String::from("ModalDialog"),
                    case_name: String::from("Modal Dialog"),
                    tags: vec![
                        String::from("modal"),
                        String::from("dialog"),
                        String::from("overlay"),
                        String::from("focus-trap"),
                    ],
                    frontend: FrontendKind::Rust,
                    source_snippet: String::from(
                        "ModalDialog::new(\"Confirm Action\", title)\n  .push(Text::new(body))\n  .action(Button::new(\"Cancel\").variant(TriggerIntent::Secondary))\n  .action(Button::new(\"Confirm\").variant(TriggerIntent::Primary))",
                    ),
                    ts_script: None,
                    knobs: vec![
                        KnobSpec::new(
                            "title",
                            "Dialog Title",
                            KnobValue::String(String::from("Publish Design Tokens?")),
                        ),
                        KnobSpec::new("open", "Dialog Visible", KnobValue::Bool(true)),
                        KnobSpec::new("destructive", "Destructive Confirm", KnobValue::Bool(false)),
                    ],
                },
                UseCaseEntry {
                    id: String::from("tabs-and-tree"),
                    folder: String::from("Forma-Rust"),
                    category: String::from("Navigation"),
                    component: String::from("Tabs & TreeView"),
                    case_name: String::from("Tabs & TreeView"),
                    tags: vec![
                        String::from("tabs"),
                        String::from("tree"),
                        String::from("navigation"),
                        String::from("hierarchy"),
                    ],
                    frontend: FrontendKind::Rust,
                    source_snippet: String::from(
                        "Element::column(12.0)\n  .push(Tabs::new(\"Workspace Tabs\", [\"Overview\", \"Tokens\", \"Events\"], &tabs_state))\n  .push(TreeView::new(\"Package Tree\", roots))",
                    ),
                    ts_script: None,
                    knobs: vec![
                        KnobSpec::new(
                            "tab_index",
                            "Active Tab",
                            KnobValue::Enum {
                                index: 0,
                                options: vec![
                                    String::from("Overview"),
                                    String::from("Tokens"),
                                    String::from("Events"),
                                ],
                            },
                        ),
                        KnobSpec::new("expanded", "Expand Subtree", KnobValue::Bool(true)),
                    ],
                },
                UseCaseEntry {
                    id: String::from("collection-view-10k"),
                    folder: String::from("Forma-Rust"),
                    category: String::from("Data"),
                    component: String::from("CollectionView"),
                    case_name: String::from("Collection 10k"),
                    tags: vec![
                        String::from("list"),
                        String::from("virtual"),
                        String::from("collection"),
                        String::from("10k"),
                    ],
                    frontend: FrontendKind::Rust,
                    source_snippet: String::from(
                        "CollectionView::new(\"Rows\", 10_000, |i| {\n  Element::row(8.0)\n    .push(Text::new(format!(\"Row #{i:05}\")))\n    .into()\n}).height(280.0).scroll_offset(scroll)",
                    ),
                    ts_script: None,
                    knobs: vec![
                        KnobSpec::new(
                            "scroll_px",
                            "Scroll Offset",
                            KnobValue::Slider {
                                value: 0.0,
                                min: 0.0,
                                max: 2400.0,
                                step: 40.0,
                            },
                        ),
                        KnobSpec::new("total_rows", "Total Rows", KnobValue::Int(10_000)),
                    ],
                },
                UseCaseEntry {
                    id: String::from("ts-counter"),
                    folder: String::from("Forma-TS"),
                    category: String::from("Reactive"),
                    component: String::from("CounterView"),
                    case_name: String::from("TS Counter"),
                    tags: vec![
                        String::from("ts"),
                        String::from("quickjs"),
                        String::from("counter"),
                        String::from("signal"),
                    ],
                    frontend: FrontendKind::TypeScript,
                    source_snippet: String::from(
                        "const app = FormaTS.defineView({\n  state: () => ({ count: 0 }),\n  render: (vm) => FormaTS.h(\"view\", { width: 420, height: 260, padding: 18, gap: 10 },\n    FormaTS.h(\"text\", { role: \"title\", text: \"Forma-TS Counter\" }),\n    FormaTS.h(\"text\", { role: \"body\", text: \"Count: \" + vm.state.count.get() }),\n    FormaTS.h(\"button\", { label: \"Increment\", name: \"Increment\" })\n  )\n});",
                    ),
                    #[cfg(feature = "ts")]
                    ts_script: Some(String::from(
                        r#"
globalThis.__wb_step = 1;
globalThis.__wb_label = "TS Counter";
globalThis.__wb_app = FormaTS.defineView({
  state: () => ({ count: 0 }),
  render: (vm) => FormaTS.h(
    "view",
    { width: 460, height: 320, padding: 20, gap: 12, direction: "column", background: 0 },
    FormaTS.h("text", { role: "title", text: globalThis.__wb_label }),
    FormaTS.h("text", { role: "body", text: "value=" + vm.state.count.get(), name: "value=" + vm.state.count.get() }),
    FormaTS.h("button", { label: "Increment +" + globalThis.__wb_step, name: "Increment count " + vm.state.count.get() })
  ),
});
if (globalThis.__wb_app.mount() < 0) throw new Error(forma.lastError());
globalThis.__wb_bump = () => {
  const next = globalThis.__wb_app.state.count.get() + globalThis.__wb_step;
  globalThis.__wb_app.state.count.set(next);
  return next;
};
"#,
                    )),
                    #[cfg(not(feature = "ts"))]
                    ts_script: None,
                    knobs: vec![
                        KnobSpec::new(
                            "title",
                            "Heading",
                            KnobValue::String(String::from("TS Counter")),
                        ),
                        KnobSpec::new("step", "Step", KnobValue::Int(1)),
                    ],
                },
                UseCaseEntry {
                    id: String::from("ts-selection-card"),
                    folder: String::from("Forma-TS"),
                    category: String::from("Cards"),
                    component: String::from("SelectionCard"),
                    case_name: String::from("TS Selection Card"),
                    tags: vec![
                        String::from("ts"),
                        String::from("card"),
                        String::from("selection"),
                        String::from("theme"),
                    ],
                    frontend: FrontendKind::TypeScript,
                    source_snippet: String::from(
                        "const card = FormaTS.defineView({\n  state: () => ({ selected: false }),\n  render: (vm) => FormaTS.h(\"view\", { padding: 20, gap: 10 },\n    FormaTS.h(\"text\", { role: \"title\", text: \"Theme Card\" }),\n    FormaTS.h(\"button\", { label: vm.state.selected.get() ? \"Selected\" : \"Select\" })\n  )\n});",
                    ),
                    #[cfg(feature = "ts")]
                    ts_script: Some(String::from(
                        r#"
globalThis.__wb_title = "TS Selection Card";
globalThis.__wb_app = FormaTS.defineView({
  state: () => ({ selected: false }),
  render: (vm) => FormaTS.h(
    "view",
    { width: 460, height: 320, padding: 20, gap: 12, direction: "column", background: vm.state.selected.get() ? 5 : 0 },
    FormaTS.h("text", { role: "title", text: globalThis.__wb_title }),
    FormaTS.h("text", { role: "body", text: vm.state.selected.get() ? "state=selected" : "state=idle", name: vm.state.selected.get() ? "state=selected" : "state=idle" }),
    FormaTS.h("button", { label: vm.state.selected.get() ? "Selected" : "Select Card", name: vm.state.selected.get() ? "Selected" : "Select Card" })
  ),
});
if (globalThis.__wb_app.mount() < 0) throw new Error(forma.lastError());
globalThis.__wb_toggle = () => {
  const next = !globalThis.__wb_app.state.selected.get();
  globalThis.__wb_app.state.selected.set(next);
  return next;
};
"#,
                    )),
                    #[cfg(not(feature = "ts"))]
                    ts_script: None,
                    knobs: vec![
                        KnobSpec::new(
                            "title",
                            "Card Title",
                            KnobValue::String(String::from("TS Selection Card")),
                        ),
                        KnobSpec::new("selected", "Selected", KnobValue::Bool(false)),
                    ],
                },
                UseCaseEntry {
                    id: String::from("data-table-sortable"),
                    folder: String::from("Forma-Rust"),
                    category: String::from("Data"),
                    component: String::from("DataTable"),
                    case_name: String::from("Sortable DataTable"),
                    tags: vec![
                        String::from("table"),
                        String::from("data"),
                        String::from("sort"),
                        String::from("filter"),
                        String::from("badge"),
                    ],
                    frontend: FrontendKind::Rust,
                    source_snippet: String::from(
                        "DataTable::new(\"Runtime Benchmarks\", [\"Component\", \"Platform\", \"Status\", \"Latency\"], rows)\n  .sort_col(Some((sort_col, sort_asc)))\n  .compact(compact)\n  .sort_action_prefix(\"table:sort\")",
                    ),
                    ts_script: None,
                    knobs: vec![
                        KnobSpec::new("compact", "Compact Rows", KnobValue::Bool(false)),
                        KnobSpec::new(
                            "sort_col",
                            "Sort Column",
                            KnobValue::Enum {
                                index: 0,
                                options: vec![
                                    String::from("Component"),
                                    String::from("Platform"),
                                    String::from("Status"),
                                    String::from("Latency"),
                                ],
                            },
                        ),
                        KnobSpec::new("sort_asc", "Sort Ascending", KnobValue::Bool(true)),
                        KnobSpec::new("filter", "Row Filter", KnobValue::String(String::new())),
                    ],
                },
                UseCaseEntry {
                    id: String::from("feedback-and-progress"),
                    folder: String::from("Forma-Rust"),
                    category: String::from("Feedback"),
                    component: String::from("AlertBanner"),
                    case_name: String::from("Feedback & Progress"),
                    tags: vec![
                        String::from("progress"),
                        String::from("alert"),
                        String::from("banner"),
                        String::from("badge"),
                        String::from("chip"),
                        String::from("accordion"),
                    ],
                    frontend: FrontendKind::Rust,
                    source_snippet: String::from(
                        "Element::column(10.0)\n  .push(ProgressBar::new(\"Token Sync\", progress).show_label(true))\n  .push(AlertBanner::new(tone, title, msg).dismiss_action(\"fb:dismiss\"))\n  .push(Accordion::new(\"Build Diagnostics\", expanded).action(\"fb:accordion\"))",
                    ),
                    ts_script: None,
                    knobs: vec![
                        KnobSpec::new(
                            "progress",
                            "Progress",
                            KnobValue::Slider {
                                value: 0.68,
                                min: 0.0,
                                max: 1.0,
                                step: 0.08,
                            },
                        ),
                        KnobSpec::new(
                            "tone",
                            "Banner Tone",
                            KnobValue::Enum {
                                index: 0,
                                options: vec![
                                    String::from("Info"),
                                    String::from("Success"),
                                    String::from("Warning"),
                                    String::from("Error"),
                                ],
                            },
                        ),
                        KnobSpec::new("expanded", "Accordion Open", KnobValue::Bool(true)),
                        KnobSpec::new("dismissed", "Banner Dismissed", KnobValue::Bool(false)),
                    ],
                },
                UseCaseEntry {
                    id: String::from("ergonomic-form-card"),
                    folder: String::from("Forma-Rust"),
                    category: String::from("Patterns"),
                    component: String::from("FormCard"),
                    case_name: String::from("Ergonomic Form Card"),
                    tags: vec![
                        String::from("form"),
                        String::from("card"),
                        String::from("segmented"),
                        String::from("validation"),
                        String::from("button-order"),
                    ],
                    frontend: FrontendKind::Rust,
                    source_snippet: String::from(
                        "Card::new(\"Preferences\")\n  .push(SegmentedControl::new(\"Section\", [\"Profile\", \"Security\", \"Billing\"], sec))\n  .push(Input::new(\"Display Name\", name))\n  .push(Checkbox::new(\"Accept Terms\").checked(terms))\n  .push(Toggle::new(\"Cloud Sync\").checked(sync))\n  .push(action_row_ordered_by_dlp(order))",
                    ),
                    ts_script: None,
                    knobs: vec![
                        KnobSpec::new(
                            "section",
                            "Form Section",
                            KnobValue::Enum {
                                index: 0,
                                options: vec![
                                    String::from("Profile"),
                                    String::from("Security"),
                                    String::from("Billing"),
                                ],
                            },
                        ),
                        KnobSpec::new(
                            "display_name",
                            "Display Name",
                            KnobValue::String(String::from("Elena Vance")),
                        ),
                        KnobSpec::new("accepted_terms", "Accept Terms", KnobValue::Bool(true)),
                        KnobSpec::new("cloud_sync", "Cloud Sync", KnobValue::Bool(true)),
                        KnobSpec::new(
                            "refresh_hz",
                            "Refresh Hz",
                            KnobValue::Slider {
                                value: 60.0,
                                min: 30.0,
                                max: 120.0,
                                step: 10.0,
                            },
                        ),
                    ],
                },
                UseCaseEntry {
                    id: String::from("adaptive-design-gallery"),
                    folder: String::from("Forma-Rust"),
                    category: String::from("Systems"),
                    component: String::from("DesignGallery"),
                    case_name: String::from("Adaptive Design Gallery"),
                    tags: vec![
                        String::from("dlp"),
                        String::from("wcag"),
                        String::from("contrast"),
                        String::from("dtcg"),
                        String::from("anatomy"),
                        String::from("rtl"),
                    ],
                    frontend: FrontendKind::Rust,
                    source_snippet: String::from(
                        "let ratio = forma_kernel::contrast_ratio(fg, bg);\nBadge::new(wcag_grade(ratio)).tone(tone)\n// Displays DLP anatomy, WCAG AA/AAA badges, DTCG tokens & RTL indicator",
                    ),
                    ts_script: None,
                    knobs: vec![
                        KnobSpec::new("show_anatomy", "Show Anatomy", KnobValue::Bool(true)),
                        KnobSpec::new("show_dtcg", "Show DTCG Summary", KnobValue::Bool(true)),
                    ],
                },
            ],
        }
    }
}

impl UseCaseCatalog for DefaultCatalog {
    fn entries(&self) -> &[UseCaseEntry] {
        &self.entries
    }
}
