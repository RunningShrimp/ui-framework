//! Pure-Rust `org.kde.StatusNotifierItem` + `com.canonical.dbusmenu` bridge (`SPEC-V5-05-R2`, `PC-05`).
//!
//! Shares [`crate::linux::dbus_wire`] with `portal.rs` and `atspi_dbus.rs` (`ADR-017`, zero `unsafe`).
//! Concurrent socket safety: after `RegisterStatusNotifierItem` succeeds, the background worker
//! thread is the **sole writer** to the session-bus `UnixStream`. `set_menu` mutates shared menu
//! state and sets an `AtomicBool` pending-layout flag flushed on the worker's read-timeout tick.

use std::collections::VecDeque;

use crate::linux::dbus_wire::{
    DBUS_FLAG_NO_REPLY_EXPECTED, DbusMessage, DbusMessageType, DbusValue, is_valid_bus_name,
};
use crate::shell::TraySpec;

/// Extension tag reported in [`FormaError::CapabilityDenied`].
pub const SNI_EXT: &str = "shell.linux.status_notifier";
/// StatusNotifierWatcher well-known bus name.
pub const SNI_WATCHER_BUS: &str = "org.kde.StatusNotifierWatcher";
/// StatusNotifierWatcher object path.
pub const SNI_WATCHER_PATH: &str = "/StatusNotifierWatcher";
/// StatusNotifierWatcher interface name.
pub const SNI_WATCHER_IFACE: &str = "org.kde.StatusNotifierWatcher";
/// Exported StatusNotifierItem object path.
pub const SNI_ITEM_PATH: &str = "/StatusNotifierItem";
/// Exported StatusNotifierItem interface name.
pub const SNI_ITEM_IFACE: &str = "org.kde.StatusNotifierItem";
/// Exported dbusmenu object path.
pub const DBUSMENU_PATH: &str = "/MenuBar";
/// Exported dbusmenu interface name.
pub const DBUSMENU_IFACE: &str = "com.canonical.dbusmenu";
/// Hard cap on menu items serialized in a `dbusmenu` layout tree.
pub const MAX_TRAY_MENU_ITEMS: usize = 256;
/// Hard cap on buffered tray events (drop-oldest FIFO).
pub const MAX_TRAY_EVENTS: usize = 256;

const DBUS_BUS_NAME: &str = "org.freedesktop.DBus";
const DBUS_OBJECT_PATH: &str = "/org/freedesktop/DBus";
const IFACE_PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const IFACE_INTROSPECTABLE: &str = "org.freedesktop.DBus.Introspectable";

const SNI_INTROSPECT_XML: &str = concat!(
    "<!DOCTYPE node PUBLIC \"-//freedesktop//DTD D-BUS Object Introspection 1.0//EN\" ",
    "\"http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd\">",
    "<node>",
    "<interface name=\"org.kde.StatusNotifierItem\">",
    "<method name=\"Activate\"><arg name=\"x\" type=\"i\" direction=\"in\"/><arg name=\"y\" type=\"i\" direction=\"in\"/></method>",
    "<method name=\"SecondaryActivate\"><arg name=\"x\" type=\"i\" direction=\"in\"/><arg name=\"y\" type=\"i\" direction=\"in\"/></method>",
    "<method name=\"ContextMenu\"><arg name=\"x\" type=\"i\" direction=\"in\"/><arg name=\"y\" type=\"i\" direction=\"in\"/></method>",
    "<method name=\"Scroll\"><arg name=\"delta\" type=\"i\" direction=\"in\"/><arg name=\"orientation\" type=\"s\" direction=\"in\"/></method>",
    "</interface>",
    "</node>",
);

const DBUSMENU_INTROSPECT_XML: &str = concat!(
    "<!DOCTYPE node PUBLIC \"-//freedesktop//DTD D-BUS Object Introspection 1.0//EN\" ",
    "\"http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd\">",
    "<node>",
    "<interface name=\"com.canonical.dbusmenu\">",
    "<method name=\"GetLayout\"><arg name=\"parentId\" type=\"i\" direction=\"in\"/><arg name=\"recursionDepth\" type=\"i\" direction=\"in\"/><arg name=\"propertyNames\" type=\"as\" direction=\"in\"/><arg name=\"revision\" type=\"u\" direction=\"out\"/><arg name=\"layout\" type=\"(ia{sv}av)\" direction=\"out\"/></method>",
    "<method name=\"GetGroupProperties\"><arg name=\"ids\" type=\"ai\" direction=\"in\"/><arg name=\"propertyNames\" type=\"as\" direction=\"in\"/><arg name=\"properties\" type=\"a(ia{sv})\" direction=\"out\"/></method>",
    "<method name=\"GetProperty\"><arg name=\"id\" type=\"i\" direction=\"in\"/><arg name=\"name\" type=\"s\" direction=\"in\"/><arg name=\"value\" type=\"v\" direction=\"out\"/></method>",
    "<method name=\"Event\"><arg name=\"id\" type=\"i\" direction=\"in\"/><arg name=\"eventId\" type=\"s\" direction=\"in\"/><arg name=\"data\" type=\"v\" direction=\"in\"/><arg name=\"timestamp\" type=\"u\" direction=\"in\"/></method>",
    "<method name=\"AboutToShow\"><arg name=\"id\" type=\"i\" direction=\"in\"/><arg name=\"needUpdate\" type=\"b\" direction=\"out\"/></method>",
    "<signal name=\"LayoutUpdated\"><arg name=\"revision\" type=\"u\"/><arg name=\"parent\" type=\"i\"/></signal>",
    "</interface>",
    "</node>",
);

/// Owned menu entry exported over `com.canonical.dbusmenu`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinuxTrayMenuItem {
    /// Positive item identifier (`0` is reserved for the root node).
    pub id: i32,
    /// Display label.
    pub label: String,
    /// Whether the item can be activated.
    pub enabled: bool,
    /// Whether this entry renders as a separator instead of a clickable item.
    pub separator: bool,
}

/// Owned event delivered by `StatusNotifierItem` / `com.canonical.dbusmenu`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinuxTrayEvent {
    /// Primary tray click.
    Activate {
        /// Screen X coordinate.
        x: i32,
        /// Screen Y coordinate.
        y: i32,
    },
    /// Secondary (e.g. middle) tray click.
    SecondaryActivate {
        /// Screen X coordinate.
        x: i32,
        /// Screen Y coordinate.
        y: i32,
    },
    /// Context-menu invocation requested at `(x, y)`.
    ContextMenu {
        /// Screen X coordinate.
        x: i32,
        /// Screen Y coordinate.
        y: i32,
    },
    /// Wheel scroll over the tray icon.
    Scroll {
        /// Scroll delta.
        delta: i32,
        /// Orientation string (`"vertical"` / `"horizontal"`).
        orientation: String,
    },
    /// A menu item was clicked via `com.canonical.dbusmenu.Event("clicked")`.
    MenuActivated {
        /// Activated item ID.
        id: i32,
    },
}

/// In-memory state served over `/StatusNotifierItem` and `/MenuBar`.
#[derive(Clone, Debug)]
pub struct TrayServiceState {
    pub(crate) id: String,
    pub(crate) spec: TraySpec,
    pub(crate) revision: u32,
    pub(crate) items: Vec<LinuxTrayMenuItem>,
    #[cfg_attr(
        not(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        )),
        allow(dead_code)
    )]
    pub(crate) events: VecDeque<LinuxTrayEvent>,
    #[cfg_attr(
        not(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        )),
        allow(dead_code)
    )]
    pub(crate) next_serial: u32,
}

impl TrayServiceState {
    /// Construct tray state with an initial menu item list (capped at [`MAX_TRAY_MENU_ITEMS`]).
    #[must_use]
    pub fn new(id: String, spec: TraySpec, mut items: Vec<LinuxTrayMenuItem>) -> Self {
        items.truncate(MAX_TRAY_MENU_ITEMS);
        Self {
            id,
            spec,
            revision: 1,
            items,
            events: VecDeque::new(),
            next_serial: 4,
        }
    }

    #[cfg_attr(
        not(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        )),
        allow(dead_code)
    )]
    pub(crate) fn alloc_serial(&mut self) -> u32 {
        let s = self.next_serial.max(1);
        self.next_serial = s.wrapping_add(1).max(1);
        s
    }

    #[cfg_attr(
        not(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        )),
        allow(dead_code)
    )]
    pub(crate) fn push_event(&mut self, ev: LinuxTrayEvent) {
        if self.events.len() >= MAX_TRAY_EVENTS {
            let _ = self.events.pop_front();
        }
        self.events.push_back(ev);
    }

    /// Replace menu items and bump the `dbusmenu` revision counter.
    pub fn replace_menu(&mut self, mut items: Vec<LinuxTrayMenuItem>) -> u32 {
        items.truncate(MAX_TRAY_MENU_ITEMS);
        self.items = items;
        self.revision = self.revision.wrapping_add(1).max(1);
        self.revision
    }
}

/// Build a valid unique well-known SNI bus name (`org.kde.StatusNotifierItem-{pid}-{seq}`).
#[must_use]
pub fn sni_bus_name(pid: u32, seq: u64) -> String {
    let candidate = format!("org.kde.StatusNotifierItem-{pid}-{seq}");
    debug_assert!(is_valid_bus_name(&candidate));
    candidate
}

/// Build `org.kde.StatusNotifierWatcher.RegisterStatusNotifierItem(service_name)`.
#[must_use]
pub fn build_register_sni_call(serial: u32, service_name: &str) -> DbusMessage {
    DbusMessage::method_call(
        serial,
        Some(SNI_WATCHER_BUS.to_owned()),
        SNI_WATCHER_PATH,
        Some(SNI_WATCHER_IFACE.to_owned()),
        "RegisterStatusNotifierItem",
        "s",
        vec![DbusValue::String(service_name.to_owned())],
    )
}

/// Build `org.freedesktop.DBus.NameHasOwner("org.kde.StatusNotifierWatcher")`.
#[must_use]
pub fn build_sni_watcher_probe_call(serial: u32) -> DbusMessage {
    DbusMessage::method_call(
        serial,
        Some(DBUS_BUS_NAME.to_owned()),
        DBUS_OBJECT_PATH,
        Some(DBUS_BUS_NAME.to_owned()),
        "NameHasOwner",
        "s",
        vec![DbusValue::String(SNI_WATCHER_BUS.to_owned())],
    )
}

/// Resolve a property value on `org.kde.StatusNotifierItem`.
#[must_use]
pub fn build_sni_property_value(spec: &TraySpec, id: &str, prop: &str) -> Option<DbusValue> {
    let title = spec.title.clone().unwrap_or_else(|| spec.tooltip.clone());
    match prop {
        "Category" => Some(DbusValue::String("ApplicationStatus".to_owned())),
        "Id" => Some(DbusValue::String(id.to_owned())),
        "Title" => Some(DbusValue::String(title)),
        "Status" => Some(DbusValue::String("Active".to_owned())),
        "IconName" => Some(DbusValue::String("application-x-executable".to_owned())),
        "ToolTip" => Some(DbusValue::Struct(vec![
            DbusValue::String(String::new()),
            DbusValue::Array {
                elem_sig: "(iiay)".to_owned(),
                items: Vec::new(),
            },
            DbusValue::String(title),
            DbusValue::String(spec.tooltip.clone()),
        ])),
        "ItemIsMenu" => Some(DbusValue::Bool(false)),
        "Menu" => Some(DbusValue::ObjectPath(DBUSMENU_PATH.to_owned())),
        _ => None,
    }
}

fn dict_entry_sv(key: &str, value: DbusValue) -> DbusValue {
    DbusValue::DictEntry(
        Box::new(DbusValue::String(key.to_owned())),
        Box::new(DbusValue::Variant(Box::new(value))),
    )
}

fn item_properties(item: &LinuxTrayMenuItem) -> Vec<DbusValue> {
    if item.separator {
        vec![dict_entry_sv(
            "type",
            DbusValue::String("separator".to_owned()),
        )]
    } else {
        vec![
            dict_entry_sv("label", DbusValue::String(item.label.clone())),
            dict_entry_sv("enabled", DbusValue::Bool(item.enabled)),
            dict_entry_sv("visible", DbusValue::Bool(true)),
        ]
    }
}

/// Build the `(u(ia{sv}av))` response body for `com.canonical.dbusmenu.GetLayout`.
#[must_use]
pub fn build_dbusmenu_layout(revision: u32, items: &[LinuxTrayMenuItem]) -> Vec<DbusValue> {
    let children: Vec<DbusValue> = items
        .iter()
        .take(MAX_TRAY_MENU_ITEMS)
        .map(|item| {
            DbusValue::Variant(Box::new(DbusValue::Struct(vec![
                DbusValue::Int32(item.id),
                DbusValue::Array {
                    elem_sig: "{sv}".to_owned(),
                    items: item_properties(item),
                },
                DbusValue::Array {
                    elem_sig: "v".to_owned(),
                    items: Vec::new(),
                },
            ])))
        })
        .collect();
    let root = DbusValue::Struct(vec![
        DbusValue::Int32(0),
        DbusValue::Array {
            elem_sig: "{sv}".to_owned(),
            items: vec![dict_entry_sv(
                "children-display",
                DbusValue::String("submenu".to_owned()),
            )],
        },
        DbusValue::Array {
            elem_sig: "v".to_owned(),
            items: children,
        },
    ]);
    vec![DbusValue::Uint32(revision), root]
}

/// Build the `com.canonical.dbusmenu.LayoutUpdated(revision, parent)` signal frame.
#[must_use]
pub fn build_dbusmenu_layout_updated(serial: u32, revision: u32, parent: i32) -> DbusMessage {
    DbusMessage::signal(
        serial,
        DBUSMENU_PATH,
        DBUSMENU_IFACE,
        "LayoutUpdated",
        "ui",
        vec![DbusValue::Uint32(revision), DbusValue::Int32(parent)],
    )
}

fn maybe_empty_reply(msg: &DbusMessage, reply_serial: u32) -> Option<DbusMessage> {
    if (msg.flags & DBUS_FLAG_NO_REPLY_EXPECTED) != 0 {
        None
    } else {
        Some(DbusMessage::method_return(
            reply_serial,
            msg.serial,
            msg.sender.clone(),
            "",
            Vec::new(),
        ))
    }
}

fn unknown_method(msg: &DbusMessage, reply_serial: u32) -> Option<DbusMessage> {
    if (msg.flags & DBUS_FLAG_NO_REPLY_EXPECTED) != 0 {
        return None;
    }
    Some(DbusMessage::error(
        reply_serial,
        msg.serial,
        msg.sender.clone(),
        "org.freedesktop.DBus.Error.UnknownMethod",
        format!(
            "Unknown method {}.{}",
            msg.interface.as_deref().unwrap_or(""),
            msg.member.as_deref().unwrap_or("")
        ),
    ))
}

fn build_dbusmenu_property(prop: &str) -> Option<DbusValue> {
    match prop {
        "Version" => Some(DbusValue::Uint32(3)),
        "TextDirection" => Some(DbusValue::String("ltr".to_owned())),
        "Status" => Some(DbusValue::String("normal".to_owned())),
        _ => None,
    }
}

/// Dispatch a single incoming `METHOD_CALL` targeting `/StatusNotifierItem` or `/MenuBar`.
pub fn handle_sni_or_menu_call(
    msg: &DbusMessage,
    state: &mut TrayServiceState,
    reply_serial: u32,
) -> (Option<DbusMessage>, Option<LinuxTrayEvent>) {
    if msg.msg_type != DbusMessageType::MethodCall {
        return (None, None);
    }
    let iface = msg.interface.as_deref().unwrap_or("");
    let member = msg.member.as_deref().unwrap_or("");
    let path = msg.path.as_deref().unwrap_or("");

    if iface == IFACE_INTROSPECTABLE && member == "Introspect" {
        let xml = match path {
            SNI_ITEM_PATH => SNI_INTROSPECT_XML,
            DBUSMENU_PATH => DBUSMENU_INTROSPECT_XML,
            _ => return (unknown_method(msg, reply_serial), None),
        };
        return (
            Some(DbusMessage::method_return(
                reply_serial,
                msg.serial,
                msg.sender.clone(),
                "s",
                vec![DbusValue::String(xml.to_owned())],
            )),
            None,
        );
    }

    if iface == IFACE_PROPERTIES {
        return handle_properties_call(msg, state, reply_serial, member);
    }

    match (path, iface, member) {
        (SNI_ITEM_PATH, SNI_ITEM_IFACE, "Activate") => {
            if let [DbusValue::Int32(x), DbusValue::Int32(y)] = msg.body.as_slice() {
                return (
                    maybe_empty_reply(msg, reply_serial),
                    Some(LinuxTrayEvent::Activate { x: *x, y: *y }),
                );
            }
        }
        (SNI_ITEM_PATH, SNI_ITEM_IFACE, "SecondaryActivate") => {
            if let [DbusValue::Int32(x), DbusValue::Int32(y)] = msg.body.as_slice() {
                return (
                    maybe_empty_reply(msg, reply_serial),
                    Some(LinuxTrayEvent::SecondaryActivate { x: *x, y: *y }),
                );
            }
        }
        (SNI_ITEM_PATH, SNI_ITEM_IFACE, "ContextMenu") => {
            if let [DbusValue::Int32(x), DbusValue::Int32(y)] = msg.body.as_slice() {
                return (
                    maybe_empty_reply(msg, reply_serial),
                    Some(LinuxTrayEvent::ContextMenu { x: *x, y: *y }),
                );
            }
        }
        (SNI_ITEM_PATH, SNI_ITEM_IFACE, "Scroll") => {
            if let [DbusValue::Int32(delta), DbusValue::String(orientation)] = msg.body.as_slice() {
                return (
                    maybe_empty_reply(msg, reply_serial),
                    Some(LinuxTrayEvent::Scroll {
                        delta: *delta,
                        orientation: orientation.clone(),
                    }),
                );
            }
        }
        (DBUSMENU_PATH, DBUSMENU_IFACE, "GetLayout") => {
            let body = build_dbusmenu_layout(state.revision, &state.items);
            return (
                Some(DbusMessage::method_return(
                    reply_serial,
                    msg.serial,
                    msg.sender.clone(),
                    "u(ia{sv}av)",
                    body,
                )),
                None,
            );
        }
        (DBUSMENU_PATH, DBUSMENU_IFACE, "GetGroupProperties") => {
            let req_ids: Option<Vec<i32>> = match msg.body.first() {
                Some(DbusValue::Array { items, .. }) => {
                    let mut ids = Vec::with_capacity(items.len());
                    for v in items {
                        if let DbusValue::Int32(id) = v {
                            ids.push(*id);
                        }
                    }
                    Some(ids)
                }
                _ => None,
            };
            let props: Vec<DbusValue> = state
                .items
                .iter()
                .filter(|item| {
                    req_ids
                        .as_ref()
                        .is_none_or(|ids| ids.is_empty() || ids.contains(&item.id))
                })
                .map(|item| {
                    DbusValue::Struct(vec![
                        DbusValue::Int32(item.id),
                        DbusValue::Array {
                            elem_sig: "{sv}".to_owned(),
                            items: item_properties(item),
                        },
                    ])
                })
                .collect();
            return (
                Some(DbusMessage::method_return(
                    reply_serial,
                    msg.serial,
                    msg.sender.clone(),
                    "a(ia{sv})",
                    vec![DbusValue::Array {
                        elem_sig: "(ia{sv})".to_owned(),
                        items: props,
                    }],
                )),
                None,
            );
        }
        (DBUSMENU_PATH, DBUSMENU_IFACE, "GetProperty") => {
            if let [DbusValue::Int32(id), DbusValue::String(name)] = msg.body.as_slice()
                && let Some(item) = state.items.iter().find(|it| it.id == *id)
            {
                let val = match name.as_str() {
                    "label" => Some(DbusValue::String(item.label.clone())),
                    "enabled" => Some(DbusValue::Bool(item.enabled)),
                    "visible" => Some(DbusValue::Bool(true)),
                    "type" if item.separator => Some(DbusValue::String("separator".to_owned())),
                    _ => None,
                };
                if let Some(v) = val {
                    return (
                        Some(DbusMessage::method_return(
                            reply_serial,
                            msg.serial,
                            msg.sender.clone(),
                            "v",
                            vec![DbusValue::Variant(Box::new(v))],
                        )),
                        None,
                    );
                }
            }
        }
        (DBUSMENU_PATH, DBUSMENU_IFACE, "Event") => {
            let ev = match msg.body.as_slice() {
                [DbusValue::Int32(id), DbusValue::String(event_id), _, _]
                    if event_id == "clicked" =>
                {
                    Some(LinuxTrayEvent::MenuActivated { id: *id })
                }
                _ => None,
            };
            return (maybe_empty_reply(msg, reply_serial), ev);
        }
        (DBUSMENU_PATH, DBUSMENU_IFACE, "AboutToShow") => {
            return (
                Some(DbusMessage::method_return(
                    reply_serial,
                    msg.serial,
                    msg.sender.clone(),
                    "b",
                    vec![DbusValue::Bool(false)],
                )),
                None,
            );
        }
        _ => {}
    }

    (unknown_method(msg, reply_serial), None)
}

fn handle_properties_call(
    msg: &DbusMessage,
    state: &TrayServiceState,
    reply_serial: u32,
    member: &str,
) -> (Option<DbusMessage>, Option<LinuxTrayEvent>) {
    match member {
        "Get" => {
            if let [DbusValue::String(iface), DbusValue::String(prop)] = msg.body.as_slice() {
                let value = if iface == SNI_ITEM_IFACE {
                    build_sni_property_value(&state.spec, &state.id, prop)
                } else if iface == DBUSMENU_IFACE {
                    build_dbusmenu_property(prop)
                } else {
                    None
                };
                if let Some(v) = value {
                    return (
                        Some(DbusMessage::method_return(
                            reply_serial,
                            msg.serial,
                            msg.sender.clone(),
                            "v",
                            vec![DbusValue::Variant(Box::new(v))],
                        )),
                        None,
                    );
                }
            }
            (
                Some(DbusMessage::error(
                    reply_serial,
                    msg.serial,
                    msg.sender.clone(),
                    "org.freedesktop.DBus.Error.InvalidArgs",
                    "Unknown property",
                )),
                None,
            )
        }
        "GetAll" => {
            let entries = match msg.body.first() {
                Some(DbusValue::String(iface)) if iface == SNI_ITEM_IFACE => [
                    "Category",
                    "Id",
                    "Title",
                    "Status",
                    "IconName",
                    "ToolTip",
                    "ItemIsMenu",
                    "Menu",
                ]
                .into_iter()
                .filter_map(|k| {
                    build_sni_property_value(&state.spec, &state.id, k).map(|v| dict_entry_sv(k, v))
                })
                .collect(),
                Some(DbusValue::String(iface)) if iface == DBUSMENU_IFACE => {
                    ["Version", "TextDirection", "Status"]
                        .into_iter()
                        .filter_map(|k| build_dbusmenu_property(k).map(|v| dict_entry_sv(k, v)))
                        .collect()
                }
                _ => Vec::new(),
            };
            (
                Some(DbusMessage::method_return(
                    reply_serial,
                    msg.serial,
                    msg.sender.clone(),
                    "a{sv}",
                    vec![DbusValue::Array {
                        elem_sig: "{sv}".to_owned(),
                        items: entries,
                    }],
                )),
                None,
            )
        }
        _ => (unknown_method(msg, reply_serial), None),
    }
}

#[cfg(all(
    target_os = "linux",
    not(target_env = "ohos"),
    feature = "linux-portal"
))]
mod runtime {
    use std::net::Shutdown;
    use std::os::unix::net::UnixStream;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, Instant};

    use forma_kernel::FormaError;
    use forma_runtime::capability_denied;

    use super::{
        DBUS_BUS_NAME, DBUS_OBJECT_PATH, LinuxTrayEvent, LinuxTrayMenuItem, SNI_EXT,
        TrayServiceState, build_dbusmenu_layout_updated, build_register_sni_call,
        build_sni_watcher_probe_call, handle_sni_or_menu_call, sni_bus_name,
    };
    use crate::linux::dbus_wire::transport::{
        FrameReader, ReadOutcome, clamp_socket_timeouts, read_reply_for_serial,
        sasl_external_handshake, write_all_until, write_frame_worker,
    };
    use crate::linux::dbus_wire::{
        DbusMessage, DbusMessageType, DbusValue, parse_dbus_unix_path_for,
    };
    use crate::shell::TraySpec;

    const DBUS_NAME_FLAG_DO_NOT_QUEUE: u32 = 4;
    const DBUS_REQUEST_NAME_REPLY_PRIMARY_OWNER: u32 = 1;
    const DBUS_REQUEST_NAME_REPLY_ALREADY_OWNER: u32 = 4;
    const PROBE_TIMEOUT: Duration = Duration::from_millis(200);
    const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(2);
    const HANDSHAKE_IO_TIMEOUT: Duration = Duration::from_millis(500);
    const WORKER_READ_TIMEOUT: Duration = Duration::from_millis(50);

    static SNI_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TrayInner {
        state: Mutex<TrayServiceState>,
        pending_layout_flush: AtomicBool,
        shutdown: AtomicBool,
    }

    /// Live `org.kde.StatusNotifierItem` client backed by a dedicated sole-writer worker thread.
    pub struct StatusNotifierClient {
        inner: Arc<TrayInner>,
        stream_shutdown: UnixStream,
        worker: Option<JoinHandle<()>>,
    }

    impl std::fmt::Debug for StatusNotifierClient {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("StatusNotifierClient")
                .field("has_worker", &self.worker.is_some())
                .finish()
        }
    }

    impl StatusNotifierClient {
        /// Probe whether `org.kde.StatusNotifierWatcher` currently has a bus owner.
        #[must_use]
        pub fn probe_watcher_available() -> bool {
            let Ok(addr) = std::env::var("DBUS_SESSION_BUS_ADDRESS") else {
                return false;
            };
            Self::probe_watcher_at(&addr)
        }

        pub(crate) fn probe_watcher_at(addr: &str) -> bool {
            let deadline = Instant::now() + PROBE_TIMEOUT;
            let Ok((mut stream, mut reader)) = connect_and_hello(addr, deadline) else {
                return false;
            };
            let probe = build_sni_watcher_probe_call(2);
            let Ok(bytes) = probe.encode() else {
                return false;
            };
            if write_all_until(&mut stream, &bytes, deadline, SNI_EXT).is_err() {
                return false;
            }
            let Ok(reply) = read_reply_for_serial(&mut reader, &mut stream, 2, deadline, SNI_EXT)
            else {
                return false;
            };
            matches!(reply.body.as_slice(), [DbusValue::Bool(true)])
        }

        /// Connect using `DBUS_SESSION_BUS_ADDRESS`.
        ///
        /// # Errors
        /// Returns [`FormaError::CapabilityDenied`] if the bus or `StatusNotifierWatcher` is
        /// absent, or [`FormaError::InvalidOperation`] if spawning the worker thread fails.
        pub fn connect_env(
            spec: &TraySpec,
            items: Vec<LinuxTrayMenuItem>,
        ) -> Result<Self, FormaError> {
            let addr = std::env::var("DBUS_SESSION_BUS_ADDRESS")
                .map_err(|_| capability_denied(SNI_EXT, "DBUS_SESSION_BUS_ADDRESS is not set"))?;
            Self::connect_address(&addr, spec, items)
        }

        /// Connect to an explicit D-Bus address and register a `StatusNotifierItem`.
        ///
        /// # Errors
        /// Returns [`FormaError::CapabilityDenied`] if `RequestName` or
        /// `RegisterStatusNotifierItem` fails (before spawning any worker thread), or
        /// [`FormaError::InvalidOperation`] if spawning the worker thread fails.
        pub fn connect_address(
            addr: &str,
            spec: &TraySpec,
            items: Vec<LinuxTrayMenuItem>,
        ) -> Result<Self, FormaError> {
            let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
            let (mut stream, mut reader) = connect_and_hello(addr, deadline)?;
            let seq = SNI_SEQ.fetch_add(1, Ordering::Relaxed);
            let service_name = sni_bus_name(std::process::id(), seq);

            let req = DbusMessage::method_call(
                2,
                Some(DBUS_BUS_NAME.to_owned()),
                DBUS_OBJECT_PATH,
                Some(DBUS_BUS_NAME.to_owned()),
                "RequestName",
                "su",
                vec![
                    DbusValue::String(service_name.clone()),
                    DbusValue::Uint32(DBUS_NAME_FLAG_DO_NOT_QUEUE),
                ],
            );
            write_all_until(&mut stream, &req.encode()?, deadline, SNI_EXT)?;
            let req_reply = read_reply_for_serial(&mut reader, &mut stream, 2, deadline, SNI_EXT)?;
            if req_reply.msg_type == DbusMessageType::Error
                || !matches!(
                    req_reply.body.as_slice(),
                    [DbusValue::Uint32(
                        DBUS_REQUEST_NAME_REPLY_PRIMARY_OWNER
                            | DBUS_REQUEST_NAME_REPLY_ALREADY_OWNER
                    )]
                )
            {
                return Err(capability_denied(
                    SNI_EXT,
                    format!("D-Bus RequestName '{service_name}' refused"),
                ));
            }

            // RegisterStatusNotifierItem MUST succeed BEFORE spawning any worker thread.
            let reg = build_register_sni_call(3, &service_name);
            write_all_until(&mut stream, &reg.encode()?, deadline, SNI_EXT)?;
            let reg_reply = read_reply_for_serial(&mut reader, &mut stream, 3, deadline, SNI_EXT)?;
            if reg_reply.msg_type == DbusMessageType::Error {
                return Err(capability_denied(
                    SNI_EXT,
                    format!(
                        "RegisterStatusNotifierItem failed: {}",
                        reg_reply.error_name.as_deref().unwrap_or("unknown")
                    ),
                ));
            }

            stream
                .set_read_timeout(Some(WORKER_READ_TIMEOUT))
                .map_err(|e| capability_denied(SNI_EXT, format!("set_read_timeout failed: {e}")))?;
            stream
                .set_write_timeout(Some(HANDSHAKE_IO_TIMEOUT))
                .map_err(|e| {
                    capability_denied(SNI_EXT, format!("set_write_timeout failed: {e}"))
                })?;
            let stream_shutdown = stream
                .try_clone()
                .map_err(|e| capability_denied(SNI_EXT, format!("clone D-Bus socket: {e}")))?;

            let inner = Arc::new(TrayInner {
                state: Mutex::new(TrayServiceState::new(service_name, spec.clone(), items)),
                pending_layout_flush: AtomicBool::new(false),
                shutdown: AtomicBool::new(false),
            });
            let worker_inner = Arc::clone(&inner);
            let worker = thread::Builder::new()
                .name("forma-sni-dbus".to_owned())
                .spawn(move || {
                    run_worker(stream, reader, worker_inner);
                })
                .map_err(|e| FormaError::InvalidOperation {
                    reason: format!("failed to spawn SNI worker thread: {e}"),
                })?;

            Ok(Self {
                inner,
                stream_shutdown,
                worker: Some(worker),
            })
        }

        /// Update exported `dbusmenu` items; flushed exclusively by the worker thread.
        ///
        /// # Errors
        /// Returns [`FormaError::InvalidOperation`] if the internal state lock is poisoned.
        pub fn set_menu(&self, items: Vec<LinuxTrayMenuItem>) -> Result<(), FormaError> {
            let mut state = self
                .inner
                .state
                .lock()
                .map_err(|_| FormaError::InvalidOperation {
                    reason: "SNI tray state mutex poisoned".to_owned(),
                })?;
            let _rev = state.replace_menu(items);
            drop(state);
            self.inner
                .pending_layout_flush
                .store(true, Ordering::Release);
            Ok(())
        }

        /// Drain buffered tray / menu events (owned Vec, bounded FIFO).
        #[must_use]
        pub fn take_events(&self) -> Vec<LinuxTrayEvent> {
            self.inner
                .state
                .lock()
                .map(|mut st| st.events.drain(..).collect())
                .unwrap_or_default()
        }
    }

    impl Drop for StatusNotifierClient {
        fn drop(&mut self) {
            self.inner.shutdown.store(true, Ordering::Release);
            let _ = self.stream_shutdown.shutdown(Shutdown::Both);
            if let Some(handle) = self.worker.take() {
                let _ = handle.join();
            }
        }
    }

    fn connect_and_hello(
        addr: &str,
        deadline: Instant,
    ) -> Result<(UnixStream, FrameReader), FormaError> {
        let path = parse_dbus_unix_path_for(addr, SNI_EXT)?;
        let mut stream = UnixStream::connect(&path).map_err(|e| {
            capability_denied(
                SNI_EXT,
                format!("failed to connect session bus '{path}': {e}"),
            )
        })?;
        clamp_socket_timeouts(&stream, deadline, HANDSHAKE_IO_TIMEOUT, SNI_EXT)?;
        sasl_external_handshake(&mut stream, deadline, SNI_EXT)?;
        let mut reader = FrameReader::new();
        let hello = DbusMessage::method_call(
            1,
            Some(DBUS_BUS_NAME.to_owned()),
            DBUS_OBJECT_PATH,
            Some(DBUS_BUS_NAME.to_owned()),
            "Hello",
            "",
            Vec::new(),
        );
        write_all_until(&mut stream, &hello.encode()?, deadline, SNI_EXT)?;
        let reply = read_reply_for_serial(&mut reader, &mut stream, 1, deadline, SNI_EXT)?;
        if reply.msg_type == DbusMessageType::Error {
            return Err(capability_denied(
                SNI_EXT,
                format!(
                    "session bus Hello error: {}",
                    reply.error_name.as_deref().unwrap_or("unknown")
                ),
            ));
        }
        Ok((stream, reader))
    }

    fn flush_pending_layout(stream: &mut UnixStream, inner: &TrayInner) -> bool {
        if !inner.pending_layout_flush.swap(false, Ordering::AcqRel) {
            return true;
        }
        let Ok(mut state) = inner.state.lock() else {
            return false;
        };
        let rev = state.revision;
        let serial = state.alloc_serial();
        drop(state);
        let sig = build_dbusmenu_layout_updated(serial, rev, 0);
        match sig.encode() {
            Ok(bytes) => write_frame_worker(stream, &bytes),
            Err(_) => false,
        }
    }

    fn run_worker(mut stream: UnixStream, mut reader: FrameReader, inner: Arc<TrayInner>) {
        while !inner.shutdown.load(Ordering::Acquire) {
            if !flush_pending_layout(&mut stream, &inner) {
                break;
            }
            match reader.poll_frame(&mut stream) {
                Ok(None) => {
                    if !flush_pending_layout(&mut stream, &inner) {
                        break;
                    }
                }
                Ok(Some(msg)) => {
                    let reply_opt = {
                        let Ok(mut state) = inner.state.lock() else {
                            break;
                        };
                        let reply_serial = state.alloc_serial();
                        let (reply, event) =
                            handle_sni_or_menu_call(&msg, &mut state, reply_serial);
                        if let Some(ev) = event {
                            state.push_event(ev);
                        }
                        reply
                    };
                    if let Some(reply) = reply_opt {
                        match reply.encode() {
                            Ok(bytes) => {
                                if !write_frame_worker(&mut stream, &bytes) {
                                    break;
                                }
                            }
                            Err(_) => break,
                        }
                    }
                }
                Err(ReadOutcome::Disconnected | ReadOutcome::ProtocolError) => break,
            }
        }
    }
}

#[cfg(all(
    target_os = "linux",
    not(target_env = "ohos"),
    feature = "linux-portal"
))]
pub use runtime::StatusNotifierClient;

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn sample_spec() -> TraySpec {
        TraySpec {
            tooltip: "Forma App".to_owned(),
            title: Some("Forma".to_owned()),
            icon: None,
            menu: Vec::new(),
        }
    }

    #[test]
    fn sni_properties_and_dbusmenu_layout_roundtrip() {
        let items = vec![
            LinuxTrayMenuItem {
                id: 1,
                label: "Open".to_owned(),
                enabled: true,
                separator: false,
            },
            LinuxTrayMenuItem {
                id: 2,
                label: String::new(),
                enabled: false,
                separator: true,
            },
        ];
        let mut state = TrayServiceState::new(
            "org.kde.StatusNotifierItem-1-1".to_owned(),
            sample_spec(),
            items,
        );

        let get_all = DbusMessage::method_call(
            10,
            None,
            SNI_ITEM_PATH,
            Some(IFACE_PROPERTIES.to_owned()),
            "GetAll",
            "s",
            vec![DbusValue::String(SNI_ITEM_IFACE.to_owned())],
        );
        let (reply, ev) = handle_sni_or_menu_call(&get_all, &mut state, 11);
        assert!(ev.is_none());
        let reply = reply.unwrap();
        assert_eq!(reply.msg_type, DbusMessageType::MethodReturn);
        assert_eq!(reply.signature, "a{sv}");

        let get_layout = DbusMessage::method_call(
            12,
            None,
            DBUSMENU_PATH,
            Some(DBUSMENU_IFACE.to_owned()),
            "GetLayout",
            "iias",
            vec![
                DbusValue::Int32(0),
                DbusValue::Int32(-1),
                DbusValue::Array {
                    elem_sig: "s".to_owned(),
                    items: Vec::new(),
                },
            ],
        );
        let (layout_reply, _) = handle_sni_or_menu_call(&get_layout, &mut state, 13);
        let layout_reply = layout_reply.unwrap();
        assert_eq!(layout_reply.signature, "u(ia{sv}av)");
        let encoded = layout_reply.encode().unwrap();
        let decoded = DbusMessage::decode(&encoded).unwrap();
        assert_eq!(decoded.body[0], DbusValue::Uint32(1));

        let activate = DbusMessage::method_call(
            14,
            None,
            SNI_ITEM_PATH,
            Some(SNI_ITEM_IFACE.to_owned()),
            "Activate",
            "ii",
            vec![DbusValue::Int32(12), DbusValue::Int32(34)],
        );
        let (act_reply, act_ev) = handle_sni_or_menu_call(&activate, &mut state, 15);
        assert_eq!(act_reply.unwrap().msg_type, DbusMessageType::MethodReturn);
        assert_eq!(act_ev, Some(LinuxTrayEvent::Activate { x: 12, y: 34 }));

        let menu_click = DbusMessage::method_call(
            16,
            None,
            DBUSMENU_PATH,
            Some(DBUSMENU_IFACE.to_owned()),
            "Event",
            "isvu",
            vec![
                DbusValue::Int32(1),
                DbusValue::String("clicked".to_owned()),
                DbusValue::Variant(Box::new(DbusValue::String(String::new()))),
                DbusValue::Uint32(0),
            ],
        );
        let (_, click_ev) = handle_sni_or_menu_call(&menu_click, &mut state, 17);
        assert_eq!(click_ev, Some(LinuxTrayEvent::MenuActivated { id: 1 }));

        let unknown = DbusMessage::method_call(
            18,
            None,
            SNI_ITEM_PATH,
            Some(SNI_ITEM_IFACE.to_owned()),
            "NoSuchMethod",
            "",
            Vec::new(),
        );
        let (err_reply, _) = handle_sni_or_menu_call(&unknown, &mut state, 19);
        assert_eq!(err_reply.unwrap().msg_type, DbusMessageType::Error);
    }

    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ))]
    #[test]
    fn sni_client_connects_mock_watcher_and_denies_when_absent() {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixListener;
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::thread;

        use crate::linux::dbus_wire::transport::{FrameReader, ReadOutcome};
        use forma_kernel::FormaError;

        static CTR: AtomicU64 = AtomicU64::new(0);

        fn spawn_mock_sni_bus(
            watcher_present: bool,
        ) -> (String, std::path::PathBuf, thread::JoinHandle<()>) {
            let seq = CTR.fetch_add(1, Ordering::Relaxed);
            let sock_path = std::env::temp_dir()
                .join(format!("forma-sni-test-{}-{seq}.sock", std::process::id()));
            let _ = std::fs::remove_file(&sock_path);
            let listener = UnixListener::bind(&sock_path).unwrap();
            let addr = format!("unix:path={}", sock_path.display());
            let path_clone = sock_path.clone();

            let handle = thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(std::time::Duration::from_millis(500)))
                    .unwrap();
                fn read_line(stream: &mut std::os::unix::net::UnixStream) -> Vec<u8> {
                    let mut out = Vec::new();
                    let mut b = [0u8; 1];
                    while stream.read_exact(&mut b).is_ok() {
                        out.push(b[0]);
                        if b[0] == b'\n' {
                            break;
                        }
                    }
                    out
                }
                let auth_line = read_line(&mut stream);
                assert!(!auth_line.is_empty());
                stream.write_all(b"OK 0123456789abcdef\r\n").unwrap();
                let begin_line = read_line(&mut stream);
                assert_eq!(begin_line, b"BEGIN\r\n");

                let mut reader = FrameReader::new();
                let mut out_serial = 100u32;
                let mut saw_layout_updated = false;
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
                while std::time::Instant::now() < deadline {
                    match reader.poll_frame(&mut stream) {
                        Ok(None) => continue,
                        Ok(Some(msg)) => {
                            if msg.msg_type == DbusMessageType::Signal
                                && msg.interface.as_deref() == Some(DBUSMENU_IFACE)
                                && msg.member.as_deref() == Some("LayoutUpdated")
                            {
                                saw_layout_updated = true;
                                break;
                            }
                            let member = msg.member.as_deref().unwrap_or("");
                            let reply = match member {
                                "Hello" => DbusMessage::method_return(
                                    out_serial,
                                    msg.serial,
                                    None,
                                    "s",
                                    vec![DbusValue::String(":1.9".to_owned())],
                                ),
                                "RequestName" => DbusMessage::method_return(
                                    out_serial,
                                    msg.serial,
                                    None,
                                    "u",
                                    vec![DbusValue::Uint32(1)],
                                ),
                                "RegisterStatusNotifierItem" => {
                                    if watcher_present {
                                        DbusMessage::method_return(
                                            out_serial,
                                            msg.serial,
                                            None,
                                            "",
                                            Vec::new(),
                                        )
                                    } else {
                                        DbusMessage::error(
                                            out_serial,
                                            msg.serial,
                                            None,
                                            "org.freedesktop.DBus.Error.ServiceUnknown",
                                            "StatusNotifierWatcher absent",
                                        )
                                    }
                                }
                                _ => continue,
                            };
                            out_serial += 1;
                            stream.write_all(&reply.encode().unwrap()).unwrap();
                            if member == "RegisterStatusNotifierItem" && watcher_present {
                                // Send Activate to client worker.
                                let act = DbusMessage::method_call(
                                    out_serial,
                                    None,
                                    SNI_ITEM_PATH,
                                    Some(SNI_ITEM_IFACE.to_owned()),
                                    "Activate",
                                    "ii",
                                    vec![DbusValue::Int32(5), DbusValue::Int32(6)],
                                );
                                out_serial += 1;
                                stream.write_all(&act.encode().unwrap()).unwrap();
                            }
                            if member == "RegisterStatusNotifierItem" && !watcher_present {
                                break;
                            }
                        }
                        Err(ReadOutcome::Disconnected | ReadOutcome::ProtocolError) => break,
                    }
                }
                if watcher_present {
                    assert!(saw_layout_updated, "worker must flush LayoutUpdated signal");
                }
                let _ = std::fs::remove_file(&path_clone);
            });
            (addr, sock_path, handle)
        }

        // Absent watcher must fail with CapabilityDenied before spawning any worker thread.
        let (absent_addr, absent_sock, absent_srv) = spawn_mock_sni_bus(false);
        let err = StatusNotifierClient::connect_address(&absent_addr, &sample_spec(), Vec::new())
            .expect_err("absent watcher must return CapabilityDenied");
        assert!(matches!(err, FormaError::CapabilityDenied { .. }));
        absent_srv.join().unwrap();
        let _ = std::fs::remove_file(absent_sock);

        // Present watcher connects, processes Activate, and worker flushes LayoutUpdated.
        let (ok_addr, ok_sock, ok_srv) = spawn_mock_sni_bus(true);
        let client = StatusNotifierClient::connect_address(&ok_addr, &sample_spec(), Vec::new())
            .expect("connect mock SNI watcher");
        client
            .set_menu(vec![LinuxTrayMenuItem {
                id: 1,
                label: "Quit".to_owned(),
                enabled: true,
                separator: false,
            }])
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut got_activate = false;
        while std::time::Instant::now() < deadline {
            let events = client.take_events();
            if events.contains(&LinuxTrayEvent::Activate { x: 5, y: 6 }) {
                got_activate = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(got_activate, "client must surface Activate event");
        ok_srv.join().unwrap();
        drop(client);
        let _ = std::fs::remove_file(ok_sock);
    }
}
