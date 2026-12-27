//! Wave 8B story builders for Scenarios 1, 5, and 9 (`enterprise-bi-dashboard`,
//! `ecommerce-checkout-form`, `system-settings-center`, `overlays-and-toasts`).

use std::collections::BTreeSet;

use forma_design::{
    ComboboxState, DateRangeState, NumberInputState, PaginationState, RangeSliderState,
    ToastQueueState, VirtualWindowState,
};
use forma_kernel::ColorRole;
use forma_rust_dsl::Align;
use forma_rust_dsl::prelude::{
    BadgeTone, BottomSheet, Breadcrumb, Button, Combobox, ConfirmPopover, DataTable, DatePicker,
    Drawer, DrawerSide, Element, EmptyState, FileUploadDropzone, FilterBar, FormField, Input,
    NumberInput, OtpInput, Pagination, Radio, RangeSlider, Rating, SheetDetent, ShortcutRecorder,
    Skeleton, Text, ToastStack, Tooltip, View,
};

use crate::kits::{
    CheckoutStepper, PriceTag, RadioCardGroup, RadioCardOption, SettingsRow, SettingsSection,
    StatCard, Wizard,
};
use crate::knobs::KnobState;

/// Render one of the 4 Wave 8B workbench stories, returning `None` for other story IDs.
pub(crate) fn build_wave8b_story(
    id: &str,
    knobs: &KnobState,
    compact_w: bool,
    card_w: f32,
) -> Option<View> {
    match id {
        "enterprise-bi-dashboard" => Some(build_enterprise_bi(knobs, compact_w, card_w)),
        "ecommerce-checkout-form" => Some(build_ecommerce_checkout(knobs, compact_w, card_w)),
        "system-settings-center" => Some(build_system_settings(knobs, compact_w, card_w)),
        "overlays-and-toasts" => Some(build_overlays_and_toasts(knobs, compact_w, card_w)),
        _ => None,
    }
}

fn build_enterprise_bi(knobs: &KnobState, compact_w: bool, card_w: f32) -> View {
    let view_mode = knobs.enum_index_or("view_mode", 0);
    let page = knobs.number_or("page", 1.0).round().max(1.0) as usize;
    let show_filters = knobs.bool_or("show_filters", true);
    let mut root = Element::column(if compact_w { 8.0 } else { 10.0 })
        .width(card_w)
        .push(Breadcrumb::new("BI Path", ["Home", "Analytics", "Enterprise"]).action_prefix("bc"));

    let mut kpis = Element::row(8.0).flex_wrap(true);
    kpis = kpis
        .push(
            StatCard::new("MRR", "$128.4K", "+12.4%", BadgeTone::Success)
                .footer("vs. last 30d")
                .min_width(if compact_w { 140.0 } else { 150.0 }),
        )
        .push(
            StatCard::new("Active Users", "24,910", "+6.1%", BadgeTone::Info)
                .footer("Rolling 7d")
                .min_width(if compact_w { 140.0 } else { 150.0 }),
        );
    if !compact_w {
        kpis = kpis.push(
            StatCard::new("Error Rate", "0.18%", "-0.04%", BadgeTone::Warning)
                .footer("SLO 99.9%")
                .min_width(150.0),
        );
    }
    root = root.push(kpis);

    if show_filters {
        root = root.push(
            FilterBar::new("BI Filters", ["Active", "Enterprise", "Q4"])
                .remove_action_prefix("flt_rm")
                .add_action("flt:add"),
        );
    }

    match view_mode {
        1 => {
            root = root.push(
                EmptyState::new(
                    "No matching records",
                    "Adjust active filters or reset the query window.",
                )
                .cta(Button::new("Reset Filters").action("bi:reset")),
            );
        }
        2 => {
            root = root.push(
                Element::column(8.0)
                    .push(Skeleton::bar(card_w.min(280.0), 14.0))
                    .push(Skeleton::bar(card_w.min(220.0), 12.0))
                    .push(Skeleton::card(card_w.min(480.0), 96.0)),
            );
        }
        _ => {
            let total_rows = 120usize;
            let page_size = 10usize;
            let mut pg = PaginationState::new(total_rows, page_size);
            pg.go_to(page);
            let rows: Vec<Vec<String>> = (0..total_rows)
                .map(|i| {
                    vec![
                        format!("acct-{:03}", i + 1),
                        if i % 3 == 0 {
                            "Healthy".into()
                        } else {
                            "Active".into()
                        },
                        format!("${}", (i + 1) * 420),
                    ]
                })
                .collect();
            let mut vw = VirtualWindowState::new(total_rows, 28.0, 112.0).with_overscan(0);
            vw.set_scroll_offset(((pg.current_page() - 1) * page_size) as f32 * 28.0);
            let win = vw.window();
            let mut selected = BTreeSet::new();
            selected.insert(win.start);
            if win.start + 2 < win.end {
                selected.insert(win.start + 2);
            }
            root = root
                .push(
                    DataTable::new("Accounts", ["Account", "Status", "ARR"], rows)
                        .compact(true)
                        .sticky_header(true)
                        .virtual_window(&win)
                        .selectable(&selected)
                        .row_select_action_prefix("row_sel")
                        .sort_col(Some((2, false)))
                        .sort_action_prefix("col_sort"),
                )
                .push(Pagination::from_state("Accounts Pagination", &pg).action_prefix("pg"));
        }
    }
    root.into()
}

fn build_ecommerce_checkout(knobs: &KnobState, compact_w: bool, card_w: f32) -> View {
    let step = knobs.enum_index_or("step", 2);
    let plan = knobs.enum_index_or("shipping_plan", 0);
    let invalid = knobs.bool_or("invalid_email", false);
    let qty_val = knobs.number_or("quantity", 2.0).round();
    let otp = knobs.string_or("otp", "4821");
    let stars = knobs.number_or("rating", 4.0).round() as usize;

    let num_state = NumberInputState::new(qty_val, 1.0, 20.0, 1.0, 0);
    let mut range_state = RangeSliderState::new(0.0, 500.0, 10.0, 20.0);
    range_state.set_low(50.0);
    range_state.set_high(250.0);

    let email_err = invalid.then_some("Please enter a valid billing email");
    let email_field = FormField::new(
        "Billing Email",
        Input::new(
            "Billing Email",
            if invalid {
                "not-an-email"
            } else {
                "ada@forma.dev"
            },
        ),
    )
    .required(true)
    .helper("Receipt will be sent here")
    .error(email_err);

    let plans = RadioCardGroup::new(
        "Shipping Method",
        vec![
            RadioCardOption::new("Standard", "$0.00", "3-5 business days"),
            RadioCardOption::new("Express", "$14.00", "Next-day delivery"),
        ],
        plan,
    )
    .stacked(compact_w)
    .action_prefix("ship");

    let pay_btn = Button::new("Confirm Order / Pay")
        .destructive()
        .action("checkout:pay");

    let mut controls = Element::row(12.0)
        .flex_wrap(true)
        .align(Align::Center)
        .push(NumberInput::from_state("Quantity", &num_state, 0).action_prefix("qty"))
        .push(Rating::new("Seller Rating", stars, 5).action_prefix("rate"));

    if compact_w {
        controls = controls.direction(forma_rust_dsl::prelude::Direction::Column);
    }

    Element::column(if compact_w { 8.0 } else { 10.0 })
        .width(card_w)
        .push(CheckoutStepper::new(step).action_prefix("chk_step"))
        .push(plans)
        .push(email_field)
        .push(controls)
        .push(OtpInput::new("Verification Code", otp, 6))
        .push(RangeSlider::from_state("Tip Budget", &range_state).width(card_w.min(240.0)))
        .push(
            Element::row(12.0)
                .flex_wrap(true)
                .align(Align::Center)
                .push(
                    PriceTag::new("$", "149.00")
                        .original("199.00")
                        .discount("-25%"),
                )
                .push(pay_btn),
        )
        .into()
}

fn build_system_settings(knobs: &KnobState, compact_w: bool, card_w: f32) -> View {
    let combo_open = knobs.bool_or("combo_open", false);
    let recording = knobs.bool_or("recording_shortcut", false);
    let wizard_step = knobs.enum_index_or("wizard_step", 1);

    let regions = ["us-east-1", "eu-central-1", "ap-northeast-1"];
    let mut cb = ComboboxState::new(regions.iter().map(|s| (*s).to_owned()).collect());
    if combo_open {
        cb.open();
    }
    let mut dr = DateRangeState::new();
    dr.pick(20261204);
    dr.pick(20261212);

    let section = SettingsSection::new("Workspace Preferences")
        .push(
            SettingsRow::new(
                "Deployment Region",
                "Primary edge cluster for sync",
                Combobox::from_state("Region", regions, &cb)
                    .toggle_action("cb:toggle")
                    .action_prefix("cb:pick"),
            )
            .stacked(compact_w),
        )
        .push(
            SettingsRow::new(
                "Command Shortcut",
                "Global launcher keybinding",
                ShortcutRecorder::new("Launcher Shortcut", "Cmd+K")
                    .recording(recording)
                    .record_action("sc:rec")
                    .clear_action("sc:clr"),
            )
            .stacked(compact_w),
        )
        .push(
            SettingsRow::new(
                "Telemetry Mode",
                "Opt into anonymous diagnostics",
                Radio::new("Minimal telemetry").checked(true),
            )
            .stacked(compact_w),
        );

    let lower = Element::row(10.0)
        .flex_wrap(true)
        .align(Align::Start)
        .push(DatePicker::new("Maintenance Window", 2026, 12, &dr).action_prefix("dp"))
        .push(
            FileUploadDropzone::new("Import Config", "Drop .toml or .json")
                .files(["config.toml"])
                .upload_action("upload:pick"),
        );

    Element::column(if compact_w { 8.0 } else { 10.0 })
        .width(card_w)
        .push(section)
        .push(lower)
        .push(
            Wizard::new("Onboarding", ["Profile", "Security", "Ready"], wizard_step)
                .body(
                    Text::caption("Review defaults before finishing setup.")
                        .color_role(ColorRole::TextMuted),
                )
                .actions("wiz:back", "wiz:skip", "wiz:next"),
        )
        .into()
}

fn build_overlays_and_toasts(knobs: &KnobState, compact_w: bool, card_w: f32) -> View {
    let show_tooltip = knobs.bool_or("show_tooltip", true);
    let show_confirm = knobs.bool_or("show_confirm", true);
    let show_drawer = knobs.bool_or("show_drawer", false);
    let show_sheet = knobs.bool_or("show_sheet", false);
    let show_toasts = knobs.bool_or("show_toasts", true);

    let mut root = Element::column(8.0).width(card_w);
    if show_tooltip {
        root = root.push(Tooltip::new(
            "API Token",
            "Rotated automatically every 30 days",
        ));
    }
    if show_confirm {
        root = root.push(
            ConfirmPopover::new(
                "Revoke Key",
                "Revoke API key?",
                "Active clients will disconnect.",
            )
            .labels("Keep", "Revoke")
            .cancel_action("pop:cancel")
            .confirm_action("pop:confirm")
            .destructive(true),
        );
    }
    if show_drawer {
        root = root.push(
            Drawer::new("Inspector Drawer", "Record Details")
                .side(DrawerSide::Right)
                .width(if compact_w { 260.0 } else { 300.0 })
                .close_action("drawer:close")
                .push(
                    Text::caption("Side sheet content rendered in elevated surface.")
                        .color_role(ColorRole::TextMuted),
                ),
        );
    }
    if show_sheet {
        root = root.push(
            BottomSheet::new("Filter Sheet", "Mobile Filters")
                .detent(SheetDetent::Peek)
                .close_action("sheet:close")
                .push(
                    Text::caption("Drag handle pill and peek detent.")
                        .color_role(ColorRole::TextMuted),
                ),
        );
    }
    if show_toasts {
        let mut queue = ToastQueueState::new(3);
        queue.push("Settings saved", 4000, true);
        queue.push("Sync completed", 2500, false);
        root = root.push(
            ToastStack::from_queue("Active Toasts", &queue)
                .tone(BadgeTone::Success)
                .undo_action_prefix("toast:undo")
                .dismiss_action_prefix("toast:dismiss"),
        );
    }
    if !show_tooltip && !show_confirm && !show_drawer && !show_sheet && !show_toasts {
        root = root.push(
            EmptyState::new(
                "All overlays hidden",
                "Use the Knobs panel to toggle Tooltip, ConfirmPopover, Drawer, BottomSheet, or ToastStack.",
            ),
        );
    }
    root.into()
}
