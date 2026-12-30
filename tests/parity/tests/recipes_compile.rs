//! Integration compilation and execution harness for all 8 ejectable `recipes/*/behavior_test.rs`.

#[path = "../../../recipes/ai-chat-stream/behavior_test.rs"]
mod ai_chat_stream;
#[path = "../../../recipes/auth-form/behavior_test.rs"]
mod auth_form;
#[path = "../../../recipes/charts/behavior_test.rs"]
mod charts;
#[path = "../../../recipes/crud-table/behavior_test.rs"]
mod crud_table;
#[path = "../../../recipes/dashboard-kpi/behavior_test.rs"]
mod dashboard_kpi;
#[path = "../../../recipes/markdown/behavior_test.rs"]
mod markdown;
#[path = "../../../recipes/master-detail/behavior_test.rs"]
mod master_detail;
#[path = "../../../recipes/settings-shell/behavior_test.rs"]
mod settings_shell;
