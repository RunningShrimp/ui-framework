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

/// Built-in catalog of 25 interactive stories spanning Forma-Rust and Forma-TS.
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
    /// Construct the default 25-story catalog.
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
                UseCaseEntry {
                    id: String::from("enterprise-bi-dashboard"),
                    folder: String::from("Forma-Rust"),
                    category: String::from("Scenarios"),
                    component: String::from("EnterpriseBI"),
                    case_name: String::from("Enterprise BI Dashboard"),
                    tags: vec![
                        String::from("admin"),
                        String::from("bi"),
                        String::from("table"),
                        String::from("pagination"),
                        String::from("breadcrumb"),
                        String::from("skeleton"),
                        String::from("empty"),
                    ],
                    frontend: FrontendKind::Rust,
                    source_snippet: String::from(
                        "Breadcrumb::new(\"BI Path\", [\"Home\", \"Analytics\", \"Enterprise\"])\nStatCard::new(\"MRR\", \"$128.4K\", \"+12.4%\", BadgeTone::Success)\nDataTable::new(...).virtual_window(&win).selectable(&selected).sticky_header(true)\nPagination::from_state(\"Accounts\", &pg)",
                    ),
                    ts_script: None,
                    knobs: vec![
                        KnobSpec::new(
                            "view_mode",
                            "View Mode",
                            KnobValue::Enum {
                                index: 0,
                                options: vec![
                                    String::from("Table"),
                                    String::from("Empty"),
                                    String::from("Skeleton"),
                                ],
                            },
                        ),
                        KnobSpec::new(
                            "page",
                            "Page",
                            KnobValue::Slider {
                                value: 1.0,
                                min: 1.0,
                                max: 12.0,
                                step: 1.0,
                            },
                        ),
                        KnobSpec::new("show_filters", "Show Filters", KnobValue::Bool(true)),
                    ],
                },
                UseCaseEntry {
                    id: String::from("ecommerce-checkout-form"),
                    folder: String::from("Forma-Rust"),
                    category: String::from("Scenarios"),
                    component: String::from("CheckoutForm"),
                    case_name: String::from("E-commerce Checkout Form"),
                    tags: vec![
                        String::from("checkout"),
                        String::from("form"),
                        String::from("otp"),
                        String::from("rating"),
                        String::from("price"),
                        String::from("destructive"),
                    ],
                    frontend: FrontendKind::Rust,
                    source_snippet: String::from(
                        "CheckoutStepper::new(step)\nRadioCardGroup::new(\"Shipping Method\", options, plan)\nFormField::new(\"Billing Email\", input).required(true).error(err)\nButton::new(\"Confirm Order / Pay\").destructive()",
                    ),
                    ts_script: None,
                    knobs: vec![
                        KnobSpec::new(
                            "step",
                            "Checkout Step",
                            KnobValue::Enum {
                                index: 2,
                                options: vec![
                                    String::from("Cart"),
                                    String::from("Shipping"),
                                    String::from("Payment"),
                                    String::from("Confirm"),
                                ],
                            },
                        ),
                        KnobSpec::new(
                            "shipping_plan",
                            "Shipping Plan",
                            KnobValue::Enum {
                                index: 0,
                                options: vec![String::from("Standard"), String::from("Express")],
                            },
                        ),
                        KnobSpec::new("invalid_email", "Invalid Email", KnobValue::Bool(false)),
                        KnobSpec::new(
                            "quantity",
                            "Quantity",
                            KnobValue::Slider {
                                value: 2.0,
                                min: 1.0,
                                max: 20.0,
                                step: 1.0,
                            },
                        ),
                        KnobSpec::new("otp", "OTP Code", KnobValue::String(String::from("4821"))),
                        KnobSpec::new(
                            "rating",
                            "Seller Rating",
                            KnobValue::Slider {
                                value: 4.0,
                                min: 1.0,
                                max: 5.0,
                                step: 1.0,
                            },
                        ),
                    ],
                },
                UseCaseEntry {
                    id: String::from("system-settings-center"),
                    folder: String::from("Forma-Rust"),
                    category: String::from("Scenarios"),
                    component: String::from("SettingsCenter"),
                    case_name: String::from("System Settings Center"),
                    tags: vec![
                        String::from("settings"),
                        String::from("combobox"),
                        String::from("datepicker"),
                        String::from("shortcut"),
                        String::from("upload"),
                        String::from("wizard"),
                    ],
                    frontend: FrontendKind::Rust,
                    source_snippet: String::from(
                        "SettingsSection::new(\"Workspace Preferences\")\n  .push(SettingsRow::new(\"Region\", \"Primary cluster\", Combobox::from_state(...)))\nDatePicker::new(\"Maintenance Window\", 2026, 12, &dr)\nWizard::new(\"Onboarding\", [\"Profile\", \"Security\", \"Ready\"], step)",
                    ),
                    ts_script: None,
                    knobs: vec![
                        KnobSpec::new("combo_open", "Combobox Open", KnobValue::Bool(false)),
                        KnobSpec::new(
                            "recording_shortcut",
                            "Recording Shortcut",
                            KnobValue::Bool(false),
                        ),
                        KnobSpec::new(
                            "wizard_step",
                            "Wizard Step",
                            KnobValue::Enum {
                                index: 1,
                                options: vec![
                                    String::from("Profile"),
                                    String::from("Security"),
                                    String::from("Ready"),
                                ],
                            },
                        ),
                    ],
                },
                UseCaseEntry {
                    id: String::from("overlays-and-toasts"),
                    folder: String::from("Forma-Rust"),
                    category: String::from("Scenarios"),
                    component: String::from("OverlaysToasts"),
                    case_name: String::from("Overlays & Toasts"),
                    tags: vec![
                        String::from("tooltip"),
                        String::from("popover"),
                        String::from("drawer"),
                        String::from("sheet"),
                        String::from("toast"),
                        String::from("overlay"),
                    ],
                    frontend: FrontendKind::Rust,
                    source_snippet: String::from(
                        "Tooltip::new(\"API Token\", \"Rotated automatically every 30 days\")\nConfirmPopover::new(\"Revoke Key\", ...).destructive(true)\nDrawer::new(\"Inspector Drawer\", \"Record Details\")\nBottomSheet::new(\"Filter Sheet\", \"Mobile Filters\")\nToastStack::from_queue(\"Active Toasts\", &queue)",
                    ),
                    ts_script: None,
                    knobs: vec![
                        KnobSpec::new("show_tooltip", "Show Tooltip", KnobValue::Bool(true)),
                        KnobSpec::new("show_confirm", "Show Confirm", KnobValue::Bool(true)),
                        KnobSpec::new("show_drawer", "Show Drawer", KnobValue::Bool(false)),
                        KnobSpec::new("show_sheet", "Show Sheet", KnobValue::Bool(false)),
                        KnobSpec::new("show_toasts", "Show Toasts", KnobValue::Bool(true)),
                    ],
                },
                UseCaseEntry {
                    id: String::from("ai-agent-workspace"),
                    folder: String::from("Forma-Rust"),
                    category: String::from("Scenarios"),
                    component: String::from("AiAgentWorkspace"),
                    case_name: String::from("AI Agent Workspace"),
                    tags: vec![
                        String::from("ai"),
                        String::from("agent"),
                        String::from("chat"),
                        String::from("hitl"),
                        String::from("toolcall"),
                        String::from("artifact"),
                    ],
                    frontend: FrontendKind::Rust,
                    source_snippet: String::from(
                        "ChatMessageBubble::new(ChatRole::Assistant, \"...\").streaming(streaming)\nThinkingDisclosure::new(\"Reasoning Trace\", ..., 184, 312, show_thinking)\nToolCallCard::new(\"forma_arch_lint\", ToolStatus::Succeeded, ...)\nHitlApprovalCard::new(req_id, \"apply_schema_migration\", RiskTier::Destructive, ...)\nPromptComposer::new(\"Agent Prompt\", draft).generating(streaming)",
                    ),
                    ts_script: None,
                    knobs: vec![
                        KnobSpec::new("show_thinking", "Show Thinking", KnobValue::Bool(true)),
                        KnobSpec::new("streaming", "Streaming", KnobValue::Bool(false)),
                        KnobSpec::new("approved", "HITL Approved", KnobValue::Bool(false)),
                    ],
                },
                UseCaseEntry {
                    id: String::from("ide-devtools-studio"),
                    folder: String::from("Forma-Rust"),
                    category: String::from("Scenarios"),
                    component: String::from("IdeDevToolsStudio"),
                    case_name: String::from("IDE DevTools Studio"),
                    tags: vec![
                        String::from("ide"),
                        String::from("devtools"),
                        String::from("menubar"),
                        String::from("toolbar"),
                        String::from("splitpane"),
                        String::from("codeview"),
                        String::from("palette"),
                    ],
                    frontend: FrontendKind::Rust,
                    source_snippet: String::from(
                        "MenuBar::new(\"IDE Menu\", [\"File\", \"Edit\", \"View\", \"Run\"])\nToolBar::new(\"IDE Toolbar\").group(...)\nSplitPane::new(\"IdeSplit\", ..., editor, inspector).ratio(ratio)\nCodeView::new(\"Code Editor\", code).line_numbers(true).language(SyntaxLang::Rust)\nCommandPalette::new(\"IDE Command Palette\", \"\", items)\nStatusBar::new(\"IDE Status Bar\")",
                    ),
                    ts_script: None,
                    knobs: vec![
                        KnobSpec::new(
                            "split_ratio",
                            "Split Ratio",
                            KnobValue::Slider {
                                value: 0.58,
                                min: 0.1,
                                max: 0.9,
                                step: 0.05,
                            },
                        ),
                        KnobSpec::new(
                            "active_tab",
                            "Active Tab",
                            KnobValue::Enum {
                                index: 0,
                                options: vec![
                                    String::from("main.rs"),
                                    String::from("lib.rs"),
                                    String::from("Cargo.toml"),
                                ],
                            },
                        ),
                        KnobSpec::new("show_palette", "Command Palette", KnobValue::Bool(false)),
                    ],
                },
                UseCaseEntry {
                    id: String::from("kanban-project-board"),
                    folder: String::from("Forma-Rust"),
                    category: String::from("Scenarios"),
                    component: String::from("KanbanProjectBoard"),
                    case_name: String::from("Kanban Project Board"),
                    tags: vec![
                        String::from("kanban"),
                        String::from("board"),
                        String::from("dnd"),
                        String::from("comments"),
                        String::from("presence"),
                    ],
                    frontend: FrontendKind::Rust,
                    source_snippet: String::from(
                        "PresenceAvatarStack::new(\"Active Collaborators\", avatars, 3, 3)\nKanbanBoard::new(\"Wave 8C Board\", columns, &dnd).move_prefix(\"kb:move\")\nCommentThread::new(\"Board Review\", comments).resolved(resolved)",
                    ),
                    ts_script: None,
                    knobs: vec![
                        KnobSpec::new(
                            "moved_tasks",
                            "Moved Tasks",
                            KnobValue::Slider {
                                value: 0.0,
                                min: 0.0,
                                max: 2.0,
                                step: 1.0,
                            },
                        ),
                        KnobSpec::new("thread_resolved", "Thread Resolved", KnobValue::Bool(false)),
                    ],
                },
                UseCaseEntry {
                    id: String::from("markdown-collab-doc"),
                    folder: String::from("Forma-Rust"),
                    category: String::from("Scenarios"),
                    component: String::from("MarkdownCollabDoc"),
                    case_name: String::from("Markdown Collab Doc"),
                    tags: vec![
                        String::from("markdown"),
                        String::from("inline-edit"),
                        String::from("calendar"),
                        String::from("comments"),
                        String::from("docs"),
                    ],
                    frontend: FrontendKind::Rust,
                    source_snippet: String::from(
                        "InlineEditableText::new(\"Document Title\", title, editing)\nMarkdownView::new(\"Collab Markdown Doc\", markdown).code_line_numbers(true)\nCalendarView::new(\"Milestone Calendar\", 2026, 12).events(events)\nCommentThread::new(\"Doc Comments\", comments)",
                    ),
                    ts_script: None,
                    knobs: vec![
                        KnobSpec::new("editing_title", "Editing Title", KnobValue::Bool(false)),
                        KnobSpec::new(
                            "selected_day",
                            "Selected Day",
                            KnobValue::Slider {
                                value: 27.0,
                                min: 1.0,
                                max: 31.0,
                                step: 1.0,
                            },
                        ),
                        KnobSpec::new("thread_resolved", "Thread Resolved", KnobValue::Bool(false)),
                    ],
                },
                UseCaseEntry {
                    id: String::from("mobile-social-feed"),
                    folder: String::from("Forma-Rust"),
                    category: String::from("Scenarios"),
                    component: String::from("MobileSocialFeed"),
                    case_name: String::from("Mobile Social Feed"),
                    tags: vec![
                        String::from("mobile"),
                        String::from("social"),
                        String::from("carousel"),
                        String::from("swipe"),
                        String::from("fab"),
                        String::from("navigation"),
                    ],
                    frontend: FrontendKind::Rust,
                    source_snippet: String::from(
                        "NavigationHeader::new(\"Discover\")\nPullToRefresh::new(\"Feed Refresh\", Carousel::new(...))\nSocialFeedCard::new(\"Lin Wei\", \"@linwei\", \"4m\", ...)\nSwipeActionRow::new(\"Pinned Note\", ListTile::new(...), true)\nFloatingActionButton::new(\"+ Compose\", \"Create new post\")\nBottomNavigationBar::new(\"Primary Navigation\", [...], active_tab)",
                    ),
                    ts_script: None,
                    knobs: vec![
                        KnobSpec::new(
                            "active_tab",
                            "Bottom Tab",
                            KnobValue::Enum {
                                index: 0,
                                options: vec![
                                    String::from("Home"),
                                    String::from("Feed"),
                                    String::from("Inbox"),
                                    String::from("Profile"),
                                ],
                            },
                        ),
                        KnobSpec::new("swipe_open", "Swipe Open", KnobValue::Bool(true)),
                        KnobSpec::new("refreshing", "Refreshing", KnobValue::Bool(true)),
                        KnobSpec::new("liked", "Liked Post", KnobValue::Bool(false)),
                    ],
                },
                UseCaseEntry {
                    id: String::from("iot-scada-telemetry"),
                    folder: String::from("Forma-Rust"),
                    category: String::from("Scenarios"),
                    component: String::from("IotScadaTelemetry"),
                    case_name: String::from("IoT SCADA Telemetry"),
                    tags: vec![
                        String::from("iot"),
                        String::from("scada"),
                        String::from("gauge"),
                        String::from("sparkline"),
                        String::from("logs"),
                        String::from("alarm"),
                    ],
                    frontend: FrontendKind::Rust,
                    source_snippet: String::from(
                        "AlarmBanner::new(BadgeTone::Danger, \"ALM-402\", ...)\nGauge::new(\"Core Temp\", temp, 0.0, 120.0)\nRealtimeSparkline::new(\"Edge Load\", &samples, 12)\nLevelMeter::new(\"Signal Level\", 0.78)\nPipelineGraph::new(\"SCADA Topology\", nodes)\nLogViewer::new(\"Telemetry Stream\", logs).min_level(min_level)",
                    ),
                    ts_script: None,
                    knobs: vec![
                        KnobSpec::new(
                            "log_level",
                            "Min Log Level",
                            KnobValue::Enum {
                                index: 0,
                                options: vec![
                                    String::from("TRACE"),
                                    String::from("INFO"),
                                    String::from("WARN"),
                                    String::from("ERROR"),
                                ],
                            },
                        ),
                        KnobSpec::new(
                            "temperature",
                            "Core Temp (C)",
                            KnobValue::Slider {
                                value: 74.0,
                                min: 20.0,
                                max: 115.0,
                                step: 5.0,
                            },
                        ),
                        KnobSpec::new("acknowledged", "ACK Alarm", KnobValue::Bool(false)),
                        KnobSpec::new("muted", "Mute Siren", KnobValue::Bool(false)),
                    ],
                },
                UseCaseEntry {
                    id: String::from("media-rtc-studio"),
                    folder: String::from("Forma-Rust"),
                    category: String::from("Scenarios"),
                    component: String::from("MediaRtcStudio"),
                    case_name: String::from("Media RTC Studio"),
                    tags: vec![
                        String::from("media"),
                        String::from("rtc"),
                        String::from("waveform"),
                        String::from("seekbar"),
                        String::from("call"),
                        String::from("subtitle"),
                    ],
                    frontend: FrontendKind::Rust,
                    source_snippet: String::from(
                        "ParticipantGrid::new(tiles, width)\nSubtitleOverlay::new(\"Ada\", ...)\nWaveformView::new(\"Master Waveform\", &peaks, progress)\nSeekBar::new(\"Session Seek\", current, 180.0, 240.0)\nTransportControls::new(playing, \"1.25x\", false, \"media:tx\")\nCallControlBar::new(muted, true, true, hand_raised, \"media:call\")",
                    ),
                    ts_script: None,
                    knobs: vec![
                        KnobSpec::new("playing", "Playing", KnobValue::Bool(true)),
                        KnobSpec::new("muted", "Mic Muted", KnobValue::Bool(false)),
                        KnobSpec::new(
                            "progress",
                            "Playback Progress",
                            KnobValue::Slider {
                                value: 0.42,
                                min: 0.0,
                                max: 1.0,
                                step: 0.05,
                            },
                        ),
                        KnobSpec::new("hand_raised", "Hand Raised", KnobValue::Bool(false)),
                    ],
                },
                UseCaseEntry {
                    id: String::from("vector-charts-gallery"),
                    folder: String::from("Forma-Rust"),
                    category: String::from("Charts"),
                    component: String::from("VectorChartsGallery"),
                    case_name: String::from("Vector Charts Gallery"),
                    tags: vec![
                        String::from("charts"),
                        String::from("vector"),
                        String::from("sparkline"),
                        String::from("bar"),
                        String::from("line"),
                        String::from("donut"),
                        String::from("gauge"),
                    ],
                    frontend: FrontendKind::Rust,
                    source_snippet: String::from(
                        "Sparkline::new(\"Throughput\", &data)\nBarChart::new(\"Weekly Deploys\", bars)\nLineChart::new(\"Latency Series\", series)\nDonutChart::new(\"LOC Mix\", segments)\nGauge::new(\"Thermal\", 68.0, 0.0, 100.0)\nLevelMeter::new(\"Bus A\", 0.72).vertical(true)\nWaveformView::new(\"Sample Wave\", &peaks, 0.62)",
                    ),
                    ts_script: None,
                    knobs: vec![],
                },
                UseCaseEntry {
                    id: String::from("ts-agent-approval"),
                    folder: String::from("Forma-TS"),
                    category: String::from("AI-Native"),
                    component: String::from("AgentApprovalCard"),
                    case_name: String::from("TS Agent Approval"),
                    tags: vec![
                        String::from("ts"),
                        String::from("quickjs"),
                        String::from("agent"),
                        String::from("hitl"),
                        String::from("approval"),
                    ],
                    frontend: FrontendKind::TypeScript,
                    source_snippet: String::from(
                        "const app = FormaTS.defineView({\n  state: () => ({ approvals: 0, risk: \"Destructive\" }),\n  render: (vm) => FormaTS.h(\"view\", { padding: 20, gap: 10 },\n    FormaTS.h(\"text\", { role: \"title\", text: \"Agent Approval Status\" }),\n    FormaTS.h(\"text\", { role: \"body\", text: \"Tier: \" + vm.state.risk.get() }),\n    FormaTS.h(\"button\", { label: \"Human Confirm (\" + vm.state.approvals.get() + \")\" })\n  )\n});",
                    ),
                    #[cfg(feature = "ts")]
                    ts_script: Some(String::from(
                        r#"
globalThis.__wb_risk = "Destructive";
globalThis.__wb_app = FormaTS.defineView({
  state: () => ({ approvals: 0 }),
  render: (vm) => FormaTS.h(
    "view",
    { width: 460, height: 320, padding: 20, gap: 12, direction: "column", background: 0 },
    FormaTS.h("text", { role: "title", text: "TS Agent Approval" }),
    FormaTS.h("text", { role: "body", text: "risk=" + globalThis.__wb_risk + " approvals=" + vm.state.approvals.get(), name: "risk=" + globalThis.__wb_risk + " approvals=" + vm.state.approvals.get() }),
    FormaTS.h("button", { label: "Approve (" + vm.state.approvals.get() + ")", name: "Approve request " + vm.state.approvals.get() })
  ),
});
if (globalThis.__wb_app.mount() < 0) throw new Error(forma.lastError());
globalThis.__wb_approve = () => {
  const next = globalThis.__wb_app.state.approvals.get() + 1;
  globalThis.__wb_app.state.approvals.set(next);
  return next;
};
"#,
                    )),
                    #[cfg(not(feature = "ts"))]
                    ts_script: None,
                    knobs: vec![KnobSpec::new(
                        "risk_tier",
                        "Risk Tier",
                        KnobValue::String(String::from("Destructive")),
                    )],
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
