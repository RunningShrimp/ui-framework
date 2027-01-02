//! Pure-Rust Linux AT-SPI2 D-Bus 1.0 binary wire protocol bridge (`SPEC-V4-02-R4`).
//!
//! Implements the minimal D-Bus 1.0 binary framing codec, `SASL EXTERNAL` handshake over
//! `std::os::unix::net::UnixStream`, `org.freedesktop.DBus` registration (`Hello` +
//! optional `RequestName`), introspection/properties, and
//! `org.a11y.atspi.{Accessible,Action,Component}` dispatch with zero external dependencies,
//! zero `unsafe`, and zero `libc`.

use std::collections::VecDeque;

use forma_kernel::{AxRelation, AxStates, FormaError, LiveRegion, NodeId, RiskTier, Role};
use forma_runtime::AxAction;

use crate::common::accesskit_decode::{decode_tree_update, merge_ax_update};
use crate::linux::keymap::map_atspi_action;
use crate::resolve_a11y_reverse_action;

/// Bounded FIFO capacity for queued AT-SPI2 reverse semantic actions (drop-oldest).
pub const MAX_ATSPI_ACTION_QUEUE: usize = 256;

/// `org.freedesktop.DBus.RequestName` flag: do not queue if already owned.
pub const DBUS_NAME_FLAG_DO_NOT_QUEUE: u32 = 0x04;
/// `RequestName` reply: caller became primary owner.
pub const DBUS_REQUEST_NAME_REPLY_PRIMARY_OWNER: u32 = 1;
/// `RequestName` reply: caller already owns the name.
pub const DBUS_REQUEST_NAME_REPLY_ALREADY_OWNER: u32 = 4;

/// Standard AT-SPI2 root application object path.
pub const ATSPI_ROOT_PATH: &str = "/org/a11y/atspi/accessible/root";
/// Prefix for child accessible node object paths (`/org/a11y/atspi/accessible/{raw_u64}`).
pub const ATSPI_NODE_PREFIX: &str = "/org/a11y/atspi/accessible/";
/// Standard AT-SPI2 null object path used for root `Parent` and out-of-range children.
pub const ATSPI_NULL_PATH: &str = "/org/a11y/atspi/null";
/// Well-known bus name of the AT-SPI2 desktop registry daemon (`org.a11y.atspi.Registry`).
pub const ATSPI_REGISTRY_BUS_NAME: &str = "org.a11y.atspi.Registry";

/// Default well-known bus name requested by [`AtSpiBridgeConfig::new`].
pub const DEFAULT_ATSPI_BUS_NAME: &str = "org.formaui.AtSpiBridge";
/// Default accessible application name reported on [`ATSPI_ROOT_PATH`].
pub const DEFAULT_ATSPI_APP_NAME: &str = "FormaUI";

const EXT: &str = "a11y.atspi_dbus";

const IFACE_PEER: &str = "org.freedesktop.DBus.Peer";
const IFACE_INTROSPECTABLE: &str = "org.freedesktop.DBus.Introspectable";
const IFACE_PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const IFACE_ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
const IFACE_ACTION: &str = "org.a11y.atspi.Action";
const IFACE_COMPONENT: &str = "org.a11y.atspi.Component";
#[cfg(all(unix, not(target_env = "ohos"), feature = "linux-atspi"))]
const IFACE_SOCKET: &str = "org.a11y.atspi.Socket";

const ERR_UNKNOWN_OBJECT: &str = "org.freedesktop.DBus.Error.UnknownObject";
const ERR_UNKNOWN_INTERFACE: &str = "org.freedesktop.DBus.Error.UnknownInterface";
const ERR_UNKNOWN_METHOD: &str = "org.freedesktop.DBus.Error.UnknownMethod";
const ERR_INVALID_ARGS: &str = "org.freedesktop.DBus.Error.InvalidArgs";
const ERR_UNKNOWN_PROPERTY: &str = "org.freedesktop.DBus.Error.UnknownProperty";
const ERR_PROPERTY_READ_ONLY: &str = "org.freedesktop.DBus.Error.PropertyReadOnly";

const ATSPI_ROLE_APPLICATION: u32 = 75;
const ATSPI_LAYER_WIDGET: u32 = 3;

const ATSPI_STATE_BUSY: u32 = 3;
const ATSPI_STATE_CHECKED: u32 = 4;
const ATSPI_STATE_EDITABLE: u32 = 7;
const ATSPI_STATE_ENABLED: u32 = 8;
const ATSPI_STATE_EXPANDED: u32 = 10;
const ATSPI_STATE_FOCUSABLE: u32 = 11;
const ATSPI_STATE_FOCUSED: u32 = 12;
const ATSPI_STATE_MODAL: u32 = 16;
const ATSPI_STATE_MULTISELECTABLE: u32 = 18;
const ATSPI_STATE_PRESSED: u32 = 20;
const ATSPI_STATE_SELECTED: u32 = 23;
const ATSPI_STATE_SENSITIVE: u32 = 24;
const ATSPI_STATE_SHOWING: u32 = 25;
const ATSPI_STATE_VISIBLE: u32 = 30;
const ATSPI_STATE_INDETERMINATE: u32 = 32;
const ATSPI_STATE_REQUIRED: u32 = 33;
const ATSPI_STATE_INVALID_ENTRY: u32 = 36;

fn invalid_op(reason: impl Into<String>) -> FormaError {
    FormaError::InvalidOperation {
        reason: reason.into(),
    }
}

#[cfg(all(unix, not(target_env = "ohos"), feature = "linux-atspi"))]
use crate::linux::dbus_wire::is_valid_bus_name;
use crate::linux::dbus_wire::parse_dbus_unix_path_for;
pub use crate::linux::dbus_wire::{
    DBUS_FLAG_NO_REPLY_EXPECTED, DBUS_PROTOCOL_VERSION, DbusEndian, DbusMessage, DbusMessageType,
    DbusValue, MAX_DBUS_DEPTH, MAX_DBUS_HEADER_BYTES, MAX_DBUS_MESSAGE_BYTES,
};
#[cfg(test)]
use crate::linux::dbus_wire::{
    SaslReply, encode_hex_ascii, parse_sasl_line, parse_uid_from_proc_status,
};

/// Parses the first supported `unix:path=...` entry from a D-Bus address string.
///
/// # Errors
/// Returns [`FormaError::CapabilityDenied`] if no supported `unix:path=` transport exists,
/// or on malformed percent escapes, embedded NUL, or empty path.
pub fn parse_dbus_unix_path(address: &str) -> Result<String, FormaError> {
    parse_dbus_unix_path_for(address, EXT)
}

const fn role_from_byte(role_byte: u8) -> Option<Role> {
    if role_byte == Role::Button as u8 {
        Some(Role::Button)
    } else if role_byte == Role::TextInput as u8 {
        Some(Role::TextInput)
    } else if role_byte == Role::Switch as u8 {
        Some(Role::Switch)
    } else if role_byte == Role::Checkbox as u8 {
        Some(Role::Checkbox)
    } else if role_byte == Role::Radio as u8 {
        Some(Role::Radio)
    } else if role_byte == Role::Link as u8 {
        Some(Role::Link)
    } else if role_byte == Role::Slider as u8 {
        Some(Role::Slider)
    } else if role_byte == Role::Tab as u8 {
        Some(Role::Tab)
    } else if role_byte == Role::TabPanel as u8 {
        Some(Role::TabPanel)
    } else if role_byte == Role::Dialog as u8 {
        Some(Role::Dialog)
    } else if role_byte == Role::Image as u8 {
        Some(Role::Image)
    } else if role_byte == Role::Text as u8 {
        Some(Role::Text)
    } else if role_byte == Role::Heading as u8 {
        Some(Role::Heading)
    } else if role_byte == Role::List as u8 {
        Some(Role::List)
    } else if role_byte == Role::ListItem as u8 {
        Some(Role::ListItem)
    } else if role_byte == Role::Navigation as u8 {
        Some(Role::Navigation)
    } else if role_byte == Role::Generic as u8 {
        Some(Role::Generic)
    } else if role_byte == Role::ProgressBar as u8 {
        Some(Role::ProgressBar)
    } else if role_byte == Role::Alert as u8 {
        Some(Role::Alert)
    } else if role_byte == Role::Menu as u8 {
        Some(Role::Menu)
    } else if role_byte == Role::MenuItem as u8 {
        Some(Role::MenuItem)
    } else if role_byte == Role::Tree as u8 {
        Some(Role::Tree)
    } else if role_byte == Role::Grid as u8 {
        Some(Role::Grid)
    } else if role_byte == Role::ComboBox as u8 {
        Some(Role::ComboBox)
    } else if role_byte == Role::Tooltip as u8 {
        Some(Role::Tooltip)
    } else if role_byte == Role::TabList as u8 {
        Some(Role::TabList)
    } else if role_byte == Role::Status as u8 {
        Some(Role::Status)
    } else {
        None
    }
}

const fn is_interactive_role_byte(role_byte: u8) -> bool {
    matches!(
        role_from_byte(role_byte),
        Some(
            Role::Button
                | Role::TextInput
                | Role::Switch
                | Role::Checkbox
                | Role::Radio
                | Role::Link
                | Role::Slider
                | Role::Tab
                | Role::MenuItem
                | Role::ComboBox
        )
    )
}

/// Maps `forma_kernel::Role as u8` to AT-SPI2 `AtspiRole` numeric constant (`u32`).
#[must_use]
pub const fn map_role_to_atspi(role_byte: u8) -> u32 {
    match role_from_byte(role_byte) {
        Some(Role::Button) => 43,      // ATSPI_ROLE_PUSH_BUTTON
        Some(Role::TextInput) => 79,   // ATSPI_ROLE_ENTRY
        Some(Role::Switch) => 62,      // ATSPI_ROLE_TOGGLE_BUTTON
        Some(Role::Checkbox) => 7,     // ATSPI_ROLE_CHECK_BOX
        Some(Role::Radio) => 44,       // ATSPI_ROLE_RADIO_BUTTON
        Some(Role::Link) => 88,        // ATSPI_ROLE_LINK
        Some(Role::Slider) => 51,      // ATSPI_ROLE_SLIDER
        Some(Role::Tab) => 37,         // ATSPI_ROLE_PAGE_TAB
        Some(Role::TabPanel) => 39,    // ATSPI_ROLE_PANEL
        Some(Role::Dialog) => 16,      // ATSPI_ROLE_DIALOG
        Some(Role::Image) => 27,       // ATSPI_ROLE_IMAGE
        Some(Role::Text) => 61,        // ATSPI_ROLE_TEXT
        Some(Role::Heading) => 83,     // ATSPI_ROLE_HEADING
        Some(Role::List) => 31,        // ATSPI_ROLE_LIST
        Some(Role::ListItem) => 32,    // ATSPI_ROLE_LIST_ITEM
        Some(Role::Navigation) => 110, // ATSPI_ROLE_LANDMARK
        Some(Role::Generic) | None => 39,
        Some(Role::ProgressBar) => 42, // ATSPI_ROLE_PROGRESS_BAR
        Some(Role::Alert) => 2,        // ATSPI_ROLE_ALERT
        Some(Role::Menu) => 33,        // ATSPI_ROLE_MENU
        Some(Role::MenuItem) => 35,    // ATSPI_ROLE_MENU_ITEM
        Some(Role::Tree) => 65,        // ATSPI_ROLE_TREE
        Some(Role::Grid) => 55,        // ATSPI_ROLE_TABLE
        Some(Role::ComboBox) => 11,    // ATSPI_ROLE_COMBO_BOX
        Some(Role::Tooltip) => 64,     // ATSPI_ROLE_TOOL_TIP
        Some(Role::TabList) => 38,     // ATSPI_ROLE_PAGE_TAB_LIST
        Some(Role::Status) => 54,      // ATSPI_ROLE_STATUS_BAR
    }
}

/// Maps `forma_kernel::Role as u8` to AT-SPI2 role name string (owned).
#[must_use]
pub fn atspi_role_name(role_byte: u8) -> String {
    let name = match role_from_byte(role_byte) {
        Some(Role::Button) => "push button",
        Some(Role::TextInput) => "entry",
        Some(Role::Switch) => "toggle button",
        Some(Role::Checkbox) => "check box",
        Some(Role::Radio) => "radio button",
        Some(Role::Link) => "link",
        Some(Role::Slider) => "slider",
        Some(Role::Tab) => "page tab",
        Some(Role::TabPanel) | Some(Role::Generic) | None => "panel",
        Some(Role::Dialog) => "dialog",
        Some(Role::Image) => "image",
        Some(Role::Text) => "text",
        Some(Role::Heading) => "heading",
        Some(Role::List) => "list",
        Some(Role::ListItem) => "list item",
        Some(Role::Navigation) => "landmark",
        Some(Role::ProgressBar) => "progress bar",
        Some(Role::Alert) => "alert",
        Some(Role::Menu) => "menu",
        Some(Role::MenuItem) => "menu item",
        Some(Role::Tree) => "tree",
        Some(Role::Grid) => "table",
        Some(Role::ComboBox) => "combo box",
        Some(Role::Tooltip) => "tool tip",
        Some(Role::TabList) => "page tab list",
        Some(Role::Status) => "status bar",
    };
    name.to_owned()
}

const fn set_state_bit(bits: &mut [u32; 2], bit: u32) {
    if bit < 32 {
        bits[0] |= 1u32 << bit;
    } else if bit < 64 {
        bits[1] |= 1u32 << (bit - 32);
    }
}

/// Maps `(role_byte, AxStates::bits())` to AT-SPI2 64-bit state bitset `[low, high]`.
#[must_use]
pub const fn map_states_to_atspi(role_byte: u8, states: u16) -> [u32; 2] {
    let mut bits = [0u32; 2];
    set_state_bit(&mut bits, ATSPI_STATE_SHOWING);
    set_state_bit(&mut bits, ATSPI_STATE_VISIBLE);
    if (states & AxStates::DISABLED.bits()) == 0 {
        set_state_bit(&mut bits, ATSPI_STATE_ENABLED);
        set_state_bit(&mut bits, ATSPI_STATE_SENSITIVE);
    }
    if is_interactive_role_byte(role_byte) {
        set_state_bit(&mut bits, ATSPI_STATE_FOCUSABLE);
    }
    if (states & AxStates::FOCUSED.bits()) != 0 {
        set_state_bit(&mut bits, ATSPI_STATE_FOCUSED);
    }
    if (states & AxStates::CHECKED.bits()) != 0 {
        set_state_bit(&mut bits, ATSPI_STATE_CHECKED);
    }
    if (states & AxStates::EXPANDED.bits()) != 0 {
        set_state_bit(&mut bits, ATSPI_STATE_EXPANDED);
    }
    if (states & AxStates::SELECTED.bits()) != 0 {
        set_state_bit(&mut bits, ATSPI_STATE_SELECTED);
    }
    if (states & AxStates::REQUIRED.bits()) != 0 {
        set_state_bit(&mut bits, ATSPI_STATE_REQUIRED);
    }
    if role_byte == Role::TextInput as u8 && (states & AxStates::READONLY.bits()) == 0 {
        set_state_bit(&mut bits, ATSPI_STATE_EDITABLE);
    }
    if (states & AxStates::MULTISELECTABLE.bits()) != 0 {
        set_state_bit(&mut bits, ATSPI_STATE_MULTISELECTABLE);
    }
    if (states & AxStates::INVALID.bits()) != 0 {
        set_state_bit(&mut bits, ATSPI_STATE_INVALID_ENTRY);
    }
    if (states & AxStates::BUSY.bits()) != 0 {
        set_state_bit(&mut bits, ATSPI_STATE_BUSY);
    }
    if (states & AxStates::PRESSED.bits()) != 0 {
        set_state_bit(&mut bits, ATSPI_STATE_PRESSED);
    }
    if (states & AxStates::INDETERMINATE.bits()) != 0 {
        set_state_bit(&mut bits, ATSPI_STATE_INDETERMINATE);
    }
    if (states & AxStates::MODAL.bits()) != 0 {
        set_state_bit(&mut bits, ATSPI_STATE_MODAL);
    }
    bits
}

/// Formats `/org/a11y/atspi/accessible/{raw_node_id}`.
#[must_use]
pub fn node_object_path(raw_node_id: u64) -> String {
    format!("{ATSPI_NODE_PREFIX}{raw_node_id}")
}

/// Strictly parses `/org/a11y/atspi/accessible/{raw_node_id}`.
///
/// Rejects `"root"`, empty suffix, non-ASCII digits, and leading zeros (except `"0"`).
#[must_use]
pub fn parse_node_object_path(path: &str) -> Option<u64> {
    let rest = path.strip_prefix(ATSPI_NODE_PREFIX)?;
    if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if rest.len() > 1 && rest.starts_with('0') {
        return None;
    }
    rest.parse::<u64>().ok()
}

/// Connection configuration for [`AtSpiDbusBridge`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AtSpiBridgeConfig {
    /// Application name exposed on `org.a11y.atspi.Accessible::Name` at [`ATSPI_ROOT_PATH`].
    pub app_name: String,
    /// Optional well-known bus name requested via `org.freedesktop.DBus::RequestName`.
    /// `None` registers only the bus-assigned unique name (e.g. `:1.42`).
    pub bus_name: Option<String>,
    /// When `true`, fail connection if `org.a11y.atspi.Socket.Embed` cannot register with
    /// `org.a11y.atspi.Registry`; when `false`, attempt registration opportunistically and
    /// leave [`AtSpiDbusBridge::embedded_parent`] as `None` when the registry daemon is absent.
    pub require_registry_embed: bool,
}

impl Default for AtSpiBridgeConfig {
    fn default() -> Self {
        Self::new()
    }
}

impl AtSpiBridgeConfig {
    /// Creates a default configuration using [`DEFAULT_ATSPI_APP_NAME`] and [`DEFAULT_ATSPI_BUS_NAME`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            app_name: DEFAULT_ATSPI_APP_NAME.to_owned(),
            bus_name: Some(DEFAULT_ATSPI_BUS_NAME.to_owned()),
            require_registry_embed: false,
        }
    }

    /// Overrides the accessible application name reported on the root object.
    #[must_use]
    pub fn with_app_name(mut self, name: impl Into<String>) -> Self {
        self.app_name = name.into();
        self
    }

    /// Overrides the optional well-known bus name requested on registration.
    #[must_use]
    pub fn with_bus_name(mut self, name: Option<String>) -> Self {
        self.bus_name = name;
        self
    }

    /// Requires `org.a11y.atspi.Socket.Embed` registration with `org.a11y.atspi.Registry`.
    #[must_use]
    pub fn with_require_registry_embed(mut self, require: bool) -> Self {
        self.require_registry_embed = require;
        self
    }
}

/// Exact GNOME `at-spi2-core` `AtspiRelationType` constants (`atspi-constants.h`).
pub const ATSPI_RELATION_LABELLED_BY: u32 = 2;
/// `AtspiRelationType::CONTROLLER_FOR`.
pub const ATSPI_RELATION_CONTROLLER_FOR: u32 = 3;
/// `AtspiRelationType::DESCRIBED_BY`.
pub const ATSPI_RELATION_DESCRIBED_BY: u32 = 18;
/// `AtspiRelationType::ERROR_MESSAGE`.
pub const ATSPI_RELATION_ERROR_MESSAGE: u32 = 21;

/// Maps [`AxRelation`] to GNOME `at-spi2-core` `AtspiRelationType` discriminants.
#[must_use]
pub const fn atspi_relation_type(rel: AxRelation) -> u32 {
    match rel {
        AxRelation::DescribedBy => ATSPI_RELATION_DESCRIBED_BY,
        AxRelation::ErrorMessage => ATSPI_RELATION_ERROR_MESSAGE,
        AxRelation::LabelledBy => ATSPI_RELATION_LABELLED_BY,
        AxRelation::Controls => ATSPI_RELATION_CONTROLLER_FOR,
    }
}

const fn live_region_str(live: LiveRegion) -> &'static str {
    match live {
        LiveRegion::Off => "off",
        LiveRegion::Polite => "polite",
        LiveRegion::Assertive => "assertive",
    }
}

const fn risk_tier_str(risk: RiskTier) -> &'static str {
    match risk {
        RiskTier::ReadOnly => "read_only",
        RiskTier::ReversibleMutation => "reversible",
        RiskTier::Destructive => "destructive",
    }
}

/// Owned snapshot of one AT-SPI2 accessible node decoded from AccessKit v4.
#[derive(Clone, Debug, PartialEq)]
pub struct AtSpiAxElement {
    /// Packed `NodeId` (`(index << 32) | generation`).
    pub id: u64,
    /// Role byte (`forma_kernel::Role as u8`).
    pub role: u8,
    /// Accessible name.
    pub name: String,
    /// State bitmask (`forma_kernel::AxStates::bits`).
    pub states: u16,
    /// Action intent byte (`forma_kernel::ActionIntent as u8`).
    pub intent: u8,
    /// Optional layout rectangle `[x, y, width, height]` in logical pixels.
    pub rect: Option<[f32; 4]>,
    /// Live-region announcement policy (`SPEC-V4-06-R4`).
    pub live_region: LiveRegion,
    /// Outbound semantic relations (`(AxRelation, target_packed_id)`).
    pub relations: Vec<(AxRelation, u64)>,
    /// Agent-action metadata (`(name, description, risk)`).
    pub agent_actions: Vec<(String, String, RiskTier)>,
}

enum DispatchTarget {
    Root,
    Node { idx: usize },
}

/// Pure-Rust AT-SPI2 semantic tree state, reverse-action queue, and D-Bus method dispatcher.
#[derive(Clone, Debug)]
pub struct AtSpiTreeState {
    app_name: String,
    unique_name: String,
    parent_ref: Option<(String, String)>,
    elements: Vec<AtSpiAxElement>,
    focus: Option<u64>,
    pending_actions: VecDeque<(NodeId, AxAction)>,
    next_serial: u32,
}

impl Default for AtSpiTreeState {
    fn default() -> Self {
        Self::new(DEFAULT_ATSPI_APP_NAME)
    }
}

impl AtSpiTreeState {
    /// Creates an empty AT-SPI2 tree state with the given application name.
    #[must_use]
    pub fn new(app_name: impl Into<String>) -> Self {
        Self {
            app_name: app_name.into(),
            unique_name: String::new(),
            parent_ref: None,
            elements: Vec::new(),
            focus: None,
            pending_actions: VecDeque::new(),
            next_serial: 1,
        }
    }

    /// Decodes and incrementally merges an AccessKit v4 update into this state.
    ///
    /// Malformed payloads leave existing state unchanged.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `bytes` is not a valid AccessKit v4 update.
    pub fn apply_accesskit(&mut self, bytes: &[u8]) -> Result<(), FormaError> {
        let Some(decoded) = decode_tree_update(bytes) else {
            return Err(invalid_op("invalid AccessKit v4 tree update payload"));
        };
        merge_ax_update(
            &mut self.elements,
            &mut self.focus,
            &decoded,
            |n| AtSpiAxElement {
                id: n.id,
                role: n.role,
                name: n.name.clone(),
                states: n.states,
                intent: n.intent,
                rect: n.rect,
                live_region: n.live_region,
                relations: n.relations_tuples(),
                agent_actions: n.agent_action_tuples(),
            },
            |el| el.id,
        );
        Ok(())
    }

    /// Returns owned snapshots of all live accessible elements.
    #[must_use]
    pub fn elements(&self) -> Vec<AtSpiAxElement> {
        self.elements.clone()
    }

    /// Returns the currently focused packed node ID, if any.
    #[must_use]
    pub const fn focus(&self) -> Option<u64> {
        self.focus
    }

    /// Drains validated reverse semantic actions (`DoAction` / `GrabFocus`).
    pub fn take_semantic_actions(&mut self) -> Vec<(NodeId, AxAction)> {
        self.pending_actions.drain(..).collect()
    }

    /// Dispatches one incoming D-Bus message; returns `None` for non-calls or `NO_REPLY_EXPECTED`.
    pub fn dispatch(&mut self, msg: &DbusMessage) -> Option<DbusMessage> {
        if msg.msg_type != DbusMessageType::MethodCall {
            return None;
        }
        let suppress = (msg.flags & DBUS_FLAG_NO_REPLY_EXPECTED) != 0;
        let path = msg.path.as_deref().unwrap_or("");
        let target = if path == ATSPI_ROOT_PATH {
            DispatchTarget::Root
        } else if let Some(raw_id) = parse_node_object_path(path) {
            if let Some(idx) = self.elements.iter().position(|el| el.id == raw_id) {
                DispatchTarget::Node { idx }
            } else {
                return self.make_error(
                    suppress,
                    msg,
                    ERR_UNKNOWN_OBJECT,
                    format!("object path not found: {path}"),
                );
            }
        } else {
            return self.make_error(
                suppress,
                msg,
                ERR_UNKNOWN_OBJECT,
                format!("object path not found: {path}"),
            );
        };

        let iface = msg.interface.as_deref().unwrap_or("");
        let member = msg.member.as_deref().unwrap_or("");
        match iface {
            IFACE_PEER => self.dispatch_peer(suppress, msg, member),
            IFACE_INTROSPECTABLE => self.dispatch_introspectable(suppress, msg, &target, member),
            IFACE_PROPERTIES => self.dispatch_properties(suppress, msg, &target, member),
            IFACE_ACCESSIBLE => self.dispatch_accessible(suppress, msg, &target, member),
            IFACE_ACTION => self.dispatch_action(suppress, msg, &target, member),
            IFACE_COMPONENT => self.dispatch_component(suppress, msg, &target, member),
            _ => self.make_error(
                suppress,
                msg,
                ERR_UNKNOWN_INTERFACE,
                format!("unknown interface: {iface}"),
            ),
        }
    }

    fn alloc_serial(&mut self) -> u32 {
        let current = self.next_serial;
        let next = current.wrapping_add(1);
        self.next_serial = if next == 0 { 1 } else { next };
        current
    }

    fn make_reply(
        &mut self,
        suppress: bool,
        req: &DbusMessage,
        sig: &str,
        body: Vec<DbusValue>,
    ) -> Option<DbusMessage> {
        if suppress {
            return None;
        }
        let serial = self.alloc_serial();
        Some(DbusMessage::method_return(
            serial,
            req.serial,
            req.sender.clone(),
            sig,
            body,
        ))
    }

    fn make_error(
        &mut self,
        suppress: bool,
        req: &DbusMessage,
        error_name: &str,
        message: impl Into<String>,
    ) -> Option<DbusMessage> {
        if suppress {
            return None;
        }
        let serial = self.alloc_serial();
        Some(DbusMessage::error(
            serial,
            req.serial,
            req.sender.clone(),
            error_name,
            message,
        ))
    }

    fn enqueue_action(&mut self, item: (NodeId, AxAction)) {
        if self.pending_actions.len() >= MAX_ATSPI_ACTION_QUEUE {
            self.pending_actions.pop_front();
        }
        self.pending_actions.push_back(item);
    }

    fn is_node_interactive(&self, idx: usize) -> bool {
        self.elements
            .get(idx)
            .and_then(|el| role_from_byte(el.role))
            .is_some_and(Role::is_interactive)
    }

    fn dispatch_peer(
        &mut self,
        suppress: bool,
        msg: &DbusMessage,
        member: &str,
    ) -> Option<DbusMessage> {
        if member == "Ping" {
            if !msg.body.is_empty() {
                return self.make_error(suppress, msg, ERR_INVALID_ARGS, "Ping takes no arguments");
            }
            self.make_reply(suppress, msg, "", Vec::new())
        } else {
            self.make_error(
                suppress,
                msg,
                ERR_UNKNOWN_METHOD,
                format!("unknown method {IFACE_PEER}.{member}"),
            )
        }
    }

    fn dispatch_introspectable(
        &mut self,
        suppress: bool,
        msg: &DbusMessage,
        target: &DispatchTarget,
        member: &str,
    ) -> Option<DbusMessage> {
        if member != "Introspect" {
            return self.make_error(
                suppress,
                msg,
                ERR_UNKNOWN_METHOD,
                format!("unknown method {IFACE_INTROSPECTABLE}.{member}"),
            );
        }
        if !msg.body.is_empty() {
            return self.make_error(
                suppress,
                msg,
                ERR_INVALID_ARGS,
                "Introspect takes no arguments",
            );
        }
        let xml = match target {
            DispatchTarget::Root => {
                let mut out = String::from(
                    "<!DOCTYPE node PUBLIC \"-//freedesktop//DTD D-BUS Object Introspection 1.0//EN\" \
\"http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd\">\n<node>\n",
                );
                for iface in [
                    IFACE_PEER,
                    IFACE_INTROSPECTABLE,
                    IFACE_PROPERTIES,
                    IFACE_ACCESSIBLE,
                ] {
                    out.push_str("  <interface name=\"");
                    out.push_str(iface);
                    out.push_str("\"/>\n");
                }
                for el in &self.elements {
                    // Node names are strictly decimal u64 values (no XML escaping needed).
                    out.push_str("  <node name=\"");
                    out.push_str(&el.id.to_string());
                    out.push_str("\"/>\n");
                }
                out.push_str("</node>\n");
                out
            }
            DispatchTarget::Node { idx } => {
                let interactive = self.is_node_interactive(*idx);
                let mut out = String::from(
                    "<!DOCTYPE node PUBLIC \"-//freedesktop//DTD D-BUS Object Introspection 1.0//EN\" \
\"http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd\">\n<node>\n",
                );
                for iface in [
                    IFACE_PEER,
                    IFACE_INTROSPECTABLE,
                    IFACE_PROPERTIES,
                    IFACE_ACCESSIBLE,
                    IFACE_COMPONENT,
                ] {
                    out.push_str("  <interface name=\"");
                    out.push_str(iface);
                    out.push_str("\"/>\n");
                }
                if interactive {
                    out.push_str("  <interface name=\"");
                    out.push_str(IFACE_ACTION);
                    out.push_str("\"/>\n");
                }
                out.push_str("</node>\n");
                out
            }
        };
        self.make_reply(suppress, msg, "s", vec![DbusValue::String(xml)])
    }

    fn accessible_property(&self, target: &DispatchTarget, prop: &str) -> Option<DbusValue> {
        match (target, prop) {
            (DispatchTarget::Root, "Name") => Some(DbusValue::String(self.app_name.clone())),
            (DispatchTarget::Node { idx }, "Name") => self
                .elements
                .get(*idx)
                .map(|e| DbusValue::String(e.name.clone())),
            (_, "Description") | (_, "Locale") => Some(DbusValue::String(String::new())),
            (DispatchTarget::Root, "Parent") => {
                let (bus, path) = self
                    .parent_ref
                    .clone()
                    .unwrap_or_else(|| (String::new(), ATSPI_NULL_PATH.to_owned()));
                Some(DbusValue::Struct(vec![
                    DbusValue::String(bus),
                    DbusValue::ObjectPath(path),
                ]))
            }
            (DispatchTarget::Node { .. }, "Parent") => Some(DbusValue::Struct(vec![
                DbusValue::String(self.unique_name.clone()),
                DbusValue::ObjectPath(ATSPI_ROOT_PATH.to_owned()),
            ])),
            (DispatchTarget::Root, "ChildCount") => Some(DbusValue::Int32(
                i32::try_from(self.elements.len()).unwrap_or(i32::MAX),
            )),
            (DispatchTarget::Node { .. }, "ChildCount") => Some(DbusValue::Int32(0)),
            (DispatchTarget::Root, "AccessibleId") => Some(DbusValue::String("root".to_owned())),
            (DispatchTarget::Node { idx }, "AccessibleId") => self
                .elements
                .get(*idx)
                .map(|e| DbusValue::String(e.id.to_string())),
            _ => None,
        }
    }

    fn dispatch_properties(
        &mut self,
        suppress: bool,
        msg: &DbusMessage,
        target: &DispatchTarget,
        member: &str,
    ) -> Option<DbusMessage> {
        match member {
            "Get" => {
                let [DbusValue::String(iface), DbusValue::String(prop)] = msg.body.as_slice()
                else {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "Properties.Get expects (ss)",
                    );
                };
                match (iface.as_str(), target) {
                    (IFACE_ACCESSIBLE, _) => {
                        if let Some(val) = self.accessible_property(target, prop) {
                            self.make_reply(
                                suppress,
                                msg,
                                "v",
                                vec![DbusValue::Variant(Box::new(val))],
                            )
                        } else {
                            self.make_error(
                                suppress,
                                msg,
                                ERR_UNKNOWN_PROPERTY,
                                format!("unknown property {iface}.{prop}"),
                            )
                        }
                    }
                    (IFACE_ACTION, DispatchTarget::Node { idx }) => {
                        if prop == "NActions" {
                            let count = if self.is_node_interactive(*idx) { 2 } else { 0 };
                            self.make_reply(
                                suppress,
                                msg,
                                "v",
                                vec![DbusValue::Variant(Box::new(DbusValue::Int32(count)))],
                            )
                        } else {
                            self.make_error(
                                suppress,
                                msg,
                                ERR_UNKNOWN_PROPERTY,
                                format!("unknown property {iface}.{prop}"),
                            )
                        }
                    }
                    (IFACE_ACTION, DispatchTarget::Root)
                    | (IFACE_COMPONENT, DispatchTarget::Root) => self.make_error(
                        suppress,
                        msg,
                        ERR_UNKNOWN_INTERFACE,
                        format!("interface {iface} not exposed on root"),
                    ),
                    (IFACE_COMPONENT, DispatchTarget::Node { .. }) => self.make_error(
                        suppress,
                        msg,
                        ERR_UNKNOWN_PROPERTY,
                        format!("unknown property {iface}.{prop}"),
                    ),
                    _ => self.make_error(
                        suppress,
                        msg,
                        ERR_UNKNOWN_INTERFACE,
                        format!("unknown interface: {iface}"),
                    ),
                }
            }
            "GetAll" => {
                let [DbusValue::String(iface)] = msg.body.as_slice() else {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "Properties.GetAll expects (s)",
                    );
                };
                match (iface.as_str(), target) {
                    (IFACE_ACCESSIBLE, _) => {
                        let mut items = Vec::with_capacity(6);
                        for prop in [
                            "Name",
                            "Description",
                            "Parent",
                            "ChildCount",
                            "Locale",
                            "AccessibleId",
                        ] {
                            if let Some(val) = self.accessible_property(target, prop) {
                                items.push(DbusValue::DictEntry(
                                    Box::new(DbusValue::String(prop.to_owned())),
                                    Box::new(DbusValue::Variant(Box::new(val))),
                                ));
                            }
                        }
                        self.make_reply(
                            suppress,
                            msg,
                            "a{sv}",
                            vec![DbusValue::Array {
                                elem_sig: "{sv}".to_owned(),
                                items,
                            }],
                        )
                    }
                    (IFACE_ACTION, DispatchTarget::Node { idx }) => {
                        let count = if self.is_node_interactive(*idx) { 2 } else { 0 };
                        let items = vec![DbusValue::DictEntry(
                            Box::new(DbusValue::String("NActions".to_owned())),
                            Box::new(DbusValue::Variant(Box::new(DbusValue::Int32(count)))),
                        )];
                        self.make_reply(
                            suppress,
                            msg,
                            "a{sv}",
                            vec![DbusValue::Array {
                                elem_sig: "{sv}".to_owned(),
                                items,
                            }],
                        )
                    }
                    (IFACE_ACTION, DispatchTarget::Root)
                    | (IFACE_COMPONENT, DispatchTarget::Root) => self.make_error(
                        suppress,
                        msg,
                        ERR_UNKNOWN_INTERFACE,
                        format!("interface {iface} not exposed on root"),
                    ),
                    (IFACE_COMPONENT, DispatchTarget::Node { .. }) => self.make_reply(
                        suppress,
                        msg,
                        "a{sv}",
                        vec![DbusValue::Array {
                            elem_sig: "{sv}".to_owned(),
                            items: Vec::new(),
                        }],
                    ),
                    _ => self.make_error(
                        suppress,
                        msg,
                        ERR_UNKNOWN_INTERFACE,
                        format!("unknown interface: {iface}"),
                    ),
                }
            }
            "Set" => {
                if !matches!(
                    msg.body.as_slice(),
                    [
                        DbusValue::String(_),
                        DbusValue::String(_),
                        DbusValue::Variant(_),
                    ]
                ) {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "Properties.Set expects (ssv)",
                    );
                }
                self.make_error(
                    suppress,
                    msg,
                    ERR_PROPERTY_READ_ONLY,
                    "AT-SPI2 properties are read-only",
                )
            }
            _ => self.make_error(
                suppress,
                msg,
                ERR_UNKNOWN_METHOD,
                format!("unknown method {IFACE_PROPERTIES}.{member}"),
            ),
        }
    }

    fn dispatch_accessible(
        &mut self,
        suppress: bool,
        msg: &DbusMessage,
        target: &DispatchTarget,
        member: &str,
    ) -> Option<DbusMessage> {
        match member {
            "GetChildAtIndex" => {
                let [DbusValue::Int32(index)] = msg.body.as_slice() else {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "GetChildAtIndex expects (i)",
                    );
                };
                let child = match target {
                    DispatchTarget::Root if *index >= 0 => usize::try_from(*index)
                        .ok()
                        .and_then(|i| self.elements.get(i))
                        .map(|el| (self.unique_name.clone(), node_object_path(el.id))),
                    _ => None,
                };
                let (bus, path) =
                    child.unwrap_or_else(|| (String::new(), ATSPI_NULL_PATH.to_owned()));
                self.make_reply(
                    suppress,
                    msg,
                    "(so)",
                    vec![DbusValue::Struct(vec![
                        DbusValue::String(bus),
                        DbusValue::ObjectPath(path),
                    ])],
                )
            }
            "GetChildren" => {
                if !msg.body.is_empty() {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "GetChildren takes no arguments",
                    );
                }
                let items = match target {
                    DispatchTarget::Root => self
                        .elements
                        .iter()
                        .map(|el| {
                            DbusValue::Struct(vec![
                                DbusValue::String(self.unique_name.clone()),
                                DbusValue::ObjectPath(node_object_path(el.id)),
                            ])
                        })
                        .collect(),
                    DispatchTarget::Node { .. } => Vec::new(),
                };
                self.make_reply(
                    suppress,
                    msg,
                    "a(so)",
                    vec![DbusValue::Array {
                        elem_sig: "(so)".to_owned(),
                        items,
                    }],
                )
            }
            "GetIndexInParent" => {
                if !msg.body.is_empty() {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "GetIndexInParent takes no arguments",
                    );
                }
                let idx = match target {
                    DispatchTarget::Root => -1,
                    DispatchTarget::Node { idx } => i32::try_from(*idx).unwrap_or(i32::MAX),
                };
                self.make_reply(suppress, msg, "i", vec![DbusValue::Int32(idx)])
            }
            "GetRole" => {
                if !msg.body.is_empty() {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "GetRole takes no arguments",
                    );
                }
                let role = match target {
                    DispatchTarget::Root => ATSPI_ROLE_APPLICATION,
                    DispatchTarget::Node { idx } => self
                        .elements
                        .get(*idx)
                        .map_or(39, |e| map_role_to_atspi(e.role)),
                };
                self.make_reply(suppress, msg, "u", vec![DbusValue::Uint32(role)])
            }
            "GetRoleName" | "GetLocalizedRoleName" => {
                if !msg.body.is_empty() {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        format!("{member} takes no arguments"),
                    );
                }
                let name = match target {
                    DispatchTarget::Root => "application".to_owned(),
                    DispatchTarget::Node { idx } => self
                        .elements
                        .get(*idx)
                        .map_or_else(|| "panel".to_owned(), |e| atspi_role_name(e.role)),
                };
                self.make_reply(suppress, msg, "s", vec![DbusValue::String(name)])
            }
            "GetState" => {
                if !msg.body.is_empty() {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "GetState takes no arguments",
                    );
                }
                let [low, high] = match target {
                    DispatchTarget::Root => {
                        let mut bits = [0u32; 2];
                        set_state_bit(&mut bits, ATSPI_STATE_SHOWING);
                        set_state_bit(&mut bits, ATSPI_STATE_VISIBLE);
                        set_state_bit(&mut bits, ATSPI_STATE_ENABLED);
                        set_state_bit(&mut bits, ATSPI_STATE_SENSITIVE);
                        bits
                    }
                    DispatchTarget::Node { idx } => self
                        .elements
                        .get(*idx)
                        .map_or([0, 0], |e| map_states_to_atspi(e.role, e.states)),
                };
                self.make_reply(
                    suppress,
                    msg,
                    "au",
                    vec![DbusValue::Array {
                        elem_sig: "u".to_owned(),
                        items: vec![DbusValue::Uint32(low), DbusValue::Uint32(high)],
                    }],
                )
            }
            "GetInterfaces" => {
                if !msg.body.is_empty() {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "GetInterfaces takes no arguments",
                    );
                }
                let mut ifaces = vec![DbusValue::String(IFACE_ACCESSIBLE.to_owned())];
                if let DispatchTarget::Node { idx } = target {
                    ifaces.push(DbusValue::String(IFACE_COMPONENT.to_owned()));
                    if self.is_node_interactive(*idx) {
                        ifaces.push(DbusValue::String(IFACE_ACTION.to_owned()));
                    }
                }
                self.make_reply(
                    suppress,
                    msg,
                    "as",
                    vec![DbusValue::Array {
                        elem_sig: "s".to_owned(),
                        items: ifaces,
                    }],
                )
            }
            "GetAttributes" => {
                if !msg.body.is_empty() {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "GetAttributes takes no arguments",
                    );
                }
                let mut items = Vec::new();
                if let DispatchTarget::Node { idx } = target
                    && let Some(el) = self.elements.get(*idx)
                {
                    items.push(DbusValue::DictEntry(
                        Box::new(DbusValue::String("live".to_owned())),
                        Box::new(DbusValue::String(
                            live_region_str(el.live_region).to_owned(),
                        )),
                    ));
                    if let Some((_, err_target)) = el
                        .relations
                        .iter()
                        .find(|(kind, _)| *kind == AxRelation::ErrorMessage)
                    {
                        items.push(DbusValue::DictEntry(
                            Box::new(DbusValue::String("error-message".to_owned())),
                            Box::new(DbusValue::String(node_object_path(*err_target))),
                        ));
                    }
                    if !el.agent_actions.is_empty() {
                        let mut tokens: Vec<String> = el
                            .agent_actions
                            .iter()
                            .map(|(name, _, risk)| format!("{name}:{}", risk_tier_str(*risk)))
                            .collect();
                        tokens.sort();
                        items.push(DbusValue::DictEntry(
                            Box::new(DbusValue::String("agent-actions".to_owned())),
                            Box::new(DbusValue::String(tokens.join(","))),
                        ));
                    }
                }
                self.make_reply(
                    suppress,
                    msg,
                    "a{ss}",
                    vec![DbusValue::Array {
                        elem_sig: "{ss}".to_owned(),
                        items,
                    }],
                )
            }
            "GetRelationSet" => {
                if !msg.body.is_empty() {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "GetRelationSet takes no arguments",
                    );
                }
                let items = match target {
                    DispatchTarget::Root => Vec::new(),
                    DispatchTarget::Node { idx } => {
                        self.elements.get(*idx).map_or_else(Vec::new, |el| {
                            el.relations
                                .iter()
                                .map(|&(kind, target_id)| {
                                    DbusValue::Struct(vec![
                                        DbusValue::Uint32(atspi_relation_type(kind)),
                                        DbusValue::Array {
                                            elem_sig: "o".to_owned(),
                                            items: vec![DbusValue::ObjectPath(node_object_path(
                                                target_id,
                                            ))],
                                        },
                                    ])
                                })
                                .collect()
                        })
                    }
                };
                self.make_reply(
                    suppress,
                    msg,
                    "a(uao)",
                    vec![DbusValue::Array {
                        elem_sig: "(uao)".to_owned(),
                        items,
                    }],
                )
            }
            _ => self.make_error(
                suppress,
                msg,
                ERR_UNKNOWN_METHOD,
                format!("unknown method {IFACE_ACCESSIBLE}.{member}"),
            ),
        }
    }

    fn dispatch_action(
        &mut self,
        suppress: bool,
        msg: &DbusMessage,
        target: &DispatchTarget,
        member: &str,
    ) -> Option<DbusMessage> {
        let DispatchTarget::Node { idx } = *target else {
            return self.make_error(
                suppress,
                msg,
                ERR_UNKNOWN_INTERFACE,
                "interface org.a11y.atspi.Action not exposed on root",
            );
        };
        let interactive = self.is_node_interactive(idx);
        match member {
            "GetName" => {
                let [DbusValue::Int32(action_idx)] = msg.body.as_slice() else {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "Action.GetName expects (i)",
                    );
                };
                let name = match (interactive, *action_idx) {
                    (true, 0) => "press",
                    (true, 1) => "focus",
                    _ => "",
                };
                self.make_reply(suppress, msg, "s", vec![DbusValue::String(name.to_owned())])
            }
            "GetDescription" => {
                let [DbusValue::Int32(action_idx)] = msg.body.as_slice() else {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "Action.GetDescription expects (i)",
                    );
                };
                let desc = match (interactive, *action_idx) {
                    (true, 0) => "Activate control",
                    (true, 1) => "Move keyboard focus",
                    _ => "",
                };
                self.make_reply(suppress, msg, "s", vec![DbusValue::String(desc.to_owned())])
            }
            "GetKeyBinding" => {
                let [DbusValue::Int32(_)] = msg.body.as_slice() else {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "Action.GetKeyBinding expects (i)",
                    );
                };
                self.make_reply(suppress, msg, "s", vec![DbusValue::String(String::new())])
            }
            "GetActions" => {
                if !msg.body.is_empty() {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "Action.GetActions takes no arguments",
                    );
                }
                let items = if interactive {
                    vec![
                        DbusValue::Struct(vec![
                            DbusValue::String("press".to_owned()),
                            DbusValue::String("Activate control".to_owned()),
                            DbusValue::String(String::new()),
                        ]),
                        DbusValue::Struct(vec![
                            DbusValue::String("focus".to_owned()),
                            DbusValue::String("Move keyboard focus".to_owned()),
                            DbusValue::String(String::new()),
                        ]),
                    ]
                } else {
                    Vec::new()
                };
                self.make_reply(
                    suppress,
                    msg,
                    "a(sss)",
                    vec![DbusValue::Array {
                        elem_sig: "(sss)".to_owned(),
                        items,
                    }],
                )
            }
            "DoAction" => {
                let [DbusValue::Int32(action_idx)] = msg.body.as_slice() else {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "Action.DoAction expects (i)",
                    );
                };
                let ok =
                    self.try_enqueue_node_action(idx, interactive, map_atspi_action(*action_idx));
                self.make_reply(suppress, msg, "b", vec![DbusValue::Bool(ok)])
            }
            _ => self.make_error(
                suppress,
                msg,
                ERR_UNKNOWN_METHOD,
                format!("unknown method {IFACE_ACTION}.{member}"),
            ),
        }
    }

    fn dispatch_component(
        &mut self,
        suppress: bool,
        msg: &DbusMessage,
        target: &DispatchTarget,
        member: &str,
    ) -> Option<DbusMessage> {
        let DispatchTarget::Node { idx } = *target else {
            return self.make_error(
                suppress,
                msg,
                ERR_UNKNOWN_INTERFACE,
                "interface org.a11y.atspi.Component not exposed on root",
            );
        };
        let rect = self.elements.get(idx).and_then(|e| e.rect);
        let [rx, ry, rw, rh] = rect_to_i32_tuple(rect);
        match member {
            "GetExtents" => {
                let [DbusValue::Uint32(_)] = msg.body.as_slice() else {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "Component.GetExtents expects (u)",
                    );
                };
                self.make_reply(
                    suppress,
                    msg,
                    "(iiii)",
                    vec![DbusValue::Struct(vec![
                        DbusValue::Int32(rx),
                        DbusValue::Int32(ry),
                        DbusValue::Int32(rw),
                        DbusValue::Int32(rh),
                    ])],
                )
            }
            "GetPosition" => {
                let [DbusValue::Uint32(_)] = msg.body.as_slice() else {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "Component.GetPosition expects (u)",
                    );
                };
                self.make_reply(
                    suppress,
                    msg,
                    "(ii)",
                    vec![DbusValue::Struct(vec![
                        DbusValue::Int32(rx),
                        DbusValue::Int32(ry),
                    ])],
                )
            }
            "GetSize" => {
                if !msg.body.is_empty() {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "Component.GetSize takes no arguments",
                    );
                }
                self.make_reply(
                    suppress,
                    msg,
                    "(ii)",
                    vec![DbusValue::Struct(vec![
                        DbusValue::Int32(rw),
                        DbusValue::Int32(rh),
                    ])],
                )
            }
            "Contains" => {
                let [
                    DbusValue::Int32(x),
                    DbusValue::Int32(y),
                    DbusValue::Uint32(_),
                ] = msg.body.as_slice()
                else {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "Component.Contains expects (iiu)",
                    );
                };
                let inside = rect.is_some()
                    && rw > 0
                    && rh > 0
                    && *x >= rx
                    && *x < rx.saturating_add(rw)
                    && *y >= ry
                    && *y < ry.saturating_add(rh);
                self.make_reply(suppress, msg, "b", vec![DbusValue::Bool(inside)])
            }
            "GetLayer" => {
                if !msg.body.is_empty() {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "Component.GetLayer takes no arguments",
                    );
                }
                self.make_reply(
                    suppress,
                    msg,
                    "u",
                    vec![DbusValue::Uint32(ATSPI_LAYER_WIDGET)],
                )
            }
            "GetAlpha" => {
                if !msg.body.is_empty() {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "Component.GetAlpha takes no arguments",
                    );
                }
                self.make_reply(suppress, msg, "d", vec![DbusValue::Double(1.0)])
            }
            "GrabFocus" => {
                if !msg.body.is_empty() {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "Component.GrabFocus takes no arguments",
                    );
                }
                let interactive = self.is_node_interactive(idx);
                let ok = self.try_enqueue_node_action(idx, interactive, Some(AxAction::Focus));
                self.make_reply(suppress, msg, "b", vec![DbusValue::Bool(ok)])
            }
            _ => self.make_error(
                suppress,
                msg,
                ERR_UNKNOWN_METHOD,
                format!("unknown method {IFACE_COMPONENT}.{member}"),
            ),
        }
    }

    fn try_enqueue_node_action(
        &mut self,
        idx: usize,
        interactive: bool,
        action: Option<AxAction>,
    ) -> bool {
        if !interactive {
            return false;
        }
        let Some(action) = action else {
            return false;
        };
        let Some(el) = self.elements.get(idx) else {
            return false;
        };
        if (el.states & AxStates::DISABLED.bits()) != 0 {
            return false;
        }
        let live_nodes: Vec<u64> = self.elements.iter().map(|e| e.id).collect();
        let Some(resolved) = resolve_a11y_reverse_action(el.id, &live_nodes, action) else {
            return false;
        };
        self.enqueue_action(resolved);
        true
    }
}

fn rect_to_i32_tuple(rect: Option<[f32; 4]>) -> [i32; 4] {
    let Some([x, y, w, h]) = rect else {
        return [0, 0, 0, 0];
    };
    [
        f32_to_clamped_i32(x),
        f32_to_clamped_i32(y),
        f32_to_clamped_i32(w),
        f32_to_clamped_i32(h),
    ]
}

fn f32_to_clamped_i32(value: f32) -> i32 {
    let v = f64::from(value);
    if !v.is_finite() {
        return 0;
    }
    v.round().clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
}

#[cfg(all(unix, not(target_env = "ohos"), feature = "linux-atspi"))]
mod transport {
    use std::net::Shutdown;
    use std::os::unix::net::UnixStream;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, PoisonError};
    use std::thread::{self, JoinHandle};
    use std::time::Instant;

    use forma_kernel::{FormaError, NodeId};
    use forma_runtime::{AxAction, capability_denied};

    use crate::linux::dbus_wire::transport::{
        FrameReader, HANDSHAKE_IO_TIMEOUT, HANDSHAKE_TIMEOUT, WORKER_READ_TIMEOUT,
        WORKER_WRITE_TIMEOUT, read_reply_for_serial, read_reply_for_serial_with_dispatch,
        sasl_external_handshake, write_all_until, write_frame_worker,
    };

    use super::{
        ATSPI_REGISTRY_BUS_NAME, ATSPI_ROOT_PATH, AtSpiBridgeConfig, AtSpiTreeState,
        DBUS_NAME_FLAG_DO_NOT_QUEUE, DBUS_REQUEST_NAME_REPLY_ALREADY_OWNER,
        DBUS_REQUEST_NAME_REPLY_PRIMARY_OWNER, DbusMessage, DbusMessageType, DbusValue, EXT,
        IFACE_SOCKET, invalid_op, is_valid_bus_name, parse_dbus_unix_path,
    };
    use crate::linux::dbus_wire::{is_valid_object_path, is_valid_peer_bus_name};

    fn is_registry_absent_error(error_name: &str) -> bool {
        matches!(
            error_name,
            "org.freedesktop.DBus.Error.ServiceUnknown"
                | "org.freedesktop.DBus.Error.NameHasNoOwner"
                | "org.freedesktop.DBus.Error.UnknownObject"
                | "org.freedesktop.DBus.Error.UnknownInterface"
                | "org.freedesktop.DBus.Error.UnknownMethod"
        )
    }

    pub(super) fn parse_socket_embed_reply(
        msg: &DbusMessage,
    ) -> Result<(String, String), FormaError> {
        if msg.msg_type == DbusMessageType::Error {
            return Err(capability_denied(
                EXT,
                format!(
                    "AT-SPI2 Socket.Embed returned error: {}",
                    msg.error_name.as_deref().unwrap_or("unknown")
                ),
            ));
        }
        match msg.body.as_slice() {
            [DbusValue::Struct(fields)] => match fields.as_slice() {
                [DbusValue::String(bus), DbusValue::ObjectPath(path)]
                    if is_valid_peer_bus_name(bus) && is_valid_object_path(path) =>
                {
                    Ok((bus.clone(), path.clone()))
                }
                _ => Err(capability_denied(
                    EXT,
                    "AT-SPI2 Socket.Embed reply has invalid (so) fields",
                )),
            },
            _ => Err(capability_denied(
                EXT,
                "AT-SPI2 Socket.Embed reply missing (so) struct",
            )),
        }
    }

    struct AtSpiInner {
        state: Mutex<AtSpiTreeState>,
        connected: AtomicBool,
        shutdown: AtomicBool,
        unique_name: String,
        bus_name: Option<String>,
        embedded_parent: Option<(String, String)>,
    }

    /// Live AT-SPI2 D-Bus bridge backed by a pure-Rust D-Bus 1.0 `UnixStream` worker thread.
    pub struct AtSpiDbusBridge {
        inner: Arc<AtSpiInner>,
        stream_shutdown: Option<UnixStream>,
        worker: Option<JoinHandle<()>>,
    }

    impl std::fmt::Debug for AtSpiDbusBridge {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("AtSpiDbusBridge")
                .field("connected", &self.is_connected())
                .field("unique_name", &self.inner.unique_name)
                .field("bus_name", &self.inner.bus_name)
                .finish_non_exhaustive()
        }
    }

    impl Drop for AtSpiDbusBridge {
        fn drop(&mut self) {
            self.inner.shutdown.store(true, Ordering::Release);
            self.inner.connected.store(false, Ordering::Release);
            if let Some(stream) = self.stream_shutdown.take() {
                let _ = stream.shutdown(Shutdown::Both);
            }
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
        }
    }

    impl AtSpiDbusBridge {
        /// Connects using `AT_SPI_BUS_ADDRESS` (preferred) or `DBUS_SESSION_BUS_ADDRESS`.
        ///
        /// # Errors
        /// Returns [`FormaError::CapabilityDenied`] if neither env var is set, transport is
        /// unsupported, socket is unreachable, or handshake fails; [`FormaError::InvalidOperation`]
        /// if `config.bus_name` is invalid or thread spawn fails.
        pub fn connect_from_env(config: AtSpiBridgeConfig) -> Result<Self, FormaError> {
            let addr = std::env::var("AT_SPI_BUS_ADDRESS")
                .ok()
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    std::env::var("DBUS_SESSION_BUS_ADDRESS")
                        .ok()
                        .filter(|s| !s.is_empty())
                })
                .ok_or_else(|| {
                    capability_denied(
                        EXT,
                        "neither AT_SPI_BUS_ADDRESS nor DBUS_SESSION_BUS_ADDRESS is set",
                    )
                })?;
            Self::connect_address(&addr, config)
        }

        /// Connects to an explicit D-Bus address (e.g. `unix:path=/tmp/dbus-xxx,guid=...`).
        ///
        /// # Errors
        /// Returns [`FormaError::CapabilityDenied`] on invalid/unsupported address, connection
        /// failure, SASL rejection, or `RequestName` refusal; [`FormaError::InvalidOperation`]
        /// if `config.bus_name` is invalid or spawning the reader thread fails.
        pub fn connect_address(
            address: &str,
            config: AtSpiBridgeConfig,
        ) -> Result<Self, FormaError> {
            if let Some(name) = config.bus_name.as_deref()
                && !is_valid_bus_name(name)
            {
                return Err(invalid_op(format!("invalid D-Bus bus name: {name:?}")));
            }
            let path = parse_dbus_unix_path(address)?;
            let mut stream = UnixStream::connect(&path).map_err(|e| {
                capability_denied(EXT, format!("failed to connect D-Bus socket '{path}': {e}"))
            })?;
            stream
                .set_read_timeout(Some(HANDSHAKE_IO_TIMEOUT))
                .map_err(|e| capability_denied(EXT, format!("failed to set read timeout: {e}")))?;
            stream
                .set_write_timeout(Some(HANDSHAKE_IO_TIMEOUT))
                .map_err(|e| capability_denied(EXT, format!("failed to set write timeout: {e}")))?;

            let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
            sasl_external_handshake(&mut stream, deadline, EXT)?;

            let mut reader = FrameReader::new();
            let hello = DbusMessage::method_call(
                1,
                Some("org.freedesktop.DBus".to_owned()),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus".to_owned()),
                "Hello",
                "",
                Vec::new(),
            );
            let hello_bytes = hello.encode()?;
            write_all_until(&mut stream, &hello_bytes, deadline, EXT)?;
            let hello_reply = read_reply_for_serial(&mut reader, &mut stream, 1, deadline, EXT)?;
            if hello_reply.msg_type == DbusMessageType::Error {
                return Err(capability_denied(
                    EXT,
                    format!(
                        "D-Bus Hello returned error: {:?}",
                        hello_reply.error_name.as_deref().unwrap_or("unknown")
                    ),
                ));
            }
            let unique_name = match hello_reply.body.as_slice() {
                [DbusValue::String(name)] if !name.is_empty() => name.clone(),
                _ => {
                    return Err(capability_denied(
                        EXT,
                        "D-Bus Hello reply missing unique bus name",
                    ));
                }
            };

            let acquired_bus_name = if let Some(name) = config.bus_name.clone() {
                let req = DbusMessage::method_call(
                    2,
                    Some("org.freedesktop.DBus".to_owned()),
                    "/org/freedesktop/DBus",
                    Some("org.freedesktop.DBus".to_owned()),
                    "RequestName",
                    "su",
                    vec![
                        DbusValue::String(name.clone()),
                        DbusValue::Uint32(DBUS_NAME_FLAG_DO_NOT_QUEUE),
                    ],
                );
                let req_bytes = req.encode()?;
                write_all_until(&mut stream, &req_bytes, deadline, EXT)?;
                let req_reply = read_reply_for_serial(&mut reader, &mut stream, 2, deadline, EXT)?;
                if req_reply.msg_type == DbusMessageType::Error {
                    return Err(capability_denied(
                        EXT,
                        format!(
                            "D-Bus RequestName returned error: {:?}",
                            req_reply.error_name.as_deref().unwrap_or("unknown")
                        ),
                    ));
                }
                match req_reply.body.as_slice() {
                    [
                        DbusValue::Uint32(
                            DBUS_REQUEST_NAME_REPLY_PRIMARY_OWNER
                            | DBUS_REQUEST_NAME_REPLY_ALREADY_OWNER,
                        ),
                    ] => Some(name),
                    other => {
                        return Err(capability_denied(
                            EXT,
                            format!("D-Bus RequestName '{name}' refused: {other:?}"),
                        ));
                    }
                }
            } else {
                None
            };

            let embed_serial = if acquired_bus_name.is_some() { 3 } else { 2 };
            let mut tree = AtSpiTreeState::new(config.app_name);
            tree.unique_name = unique_name.clone();
            tree.next_serial = embed_serial + 1;
            let state = Mutex::new(tree);

            let embed_call = DbusMessage::method_call(
                embed_serial,
                Some(ATSPI_REGISTRY_BUS_NAME.to_owned()),
                ATSPI_ROOT_PATH,
                Some(IFACE_SOCKET.to_owned()),
                "Embed",
                "(so)",
                vec![DbusValue::Struct(vec![
                    DbusValue::String(unique_name.clone()),
                    DbusValue::ObjectPath(ATSPI_ROOT_PATH.to_owned()),
                ])],
            );
            let embed_bytes = embed_call.encode()?;
            write_all_until(&mut stream, &embed_bytes, deadline, EXT)?;
            let embed_reply = read_reply_for_serial_with_dispatch(
                &mut reader,
                &mut stream,
                embed_serial,
                deadline,
                EXT,
                |msg| {
                    let mut guard = state.lock().unwrap_or_else(PoisonError::into_inner);
                    guard.dispatch(msg)
                },
            )?;
            let embedded_parent = if embed_reply.msg_type == DbusMessageType::Error
                && !config.require_registry_embed
                && embed_reply
                    .error_name
                    .as_deref()
                    .is_some_and(is_registry_absent_error)
            {
                None
            } else {
                Some(parse_socket_embed_reply(&embed_reply)?)
            };

            stream
                .set_read_timeout(Some(WORKER_READ_TIMEOUT))
                .map_err(|e| capability_denied(EXT, format!("failed to set read timeout: {e}")))?;
            stream
                .set_write_timeout(Some(WORKER_WRITE_TIMEOUT))
                .map_err(|e| capability_denied(EXT, format!("failed to set write timeout: {e}")))?;
            let stream_shutdown = stream.try_clone().map_err(|e| {
                capability_denied(EXT, format!("failed to clone D-Bus socket: {e}"))
            })?;

            {
                let mut guard = state.lock().unwrap_or_else(PoisonError::into_inner);
                guard.parent_ref = embedded_parent.clone();
            }

            let inner = Arc::new(AtSpiInner {
                state,
                connected: AtomicBool::new(true),
                shutdown: AtomicBool::new(false),
                unique_name,
                bus_name: acquired_bus_name,
                embedded_parent,
            });
            let worker_inner = Arc::clone(&inner);
            let worker = thread::Builder::new()
                .name("forma-atspi-dbus".to_owned())
                .spawn(move || {
                    while !worker_inner.shutdown.load(Ordering::Acquire) {
                        match reader.poll_frame(&mut stream) {
                            Ok(None) => continue,
                            Ok(Some(msg)) => {
                                let reply = {
                                    let mut guard = worker_inner
                                        .state
                                        .lock()
                                        .unwrap_or_else(PoisonError::into_inner);
                                    guard.dispatch(&msg)
                                };
                                // Lock is released BEFORE performing socket writes.
                                if let Some(reply_msg) = reply {
                                    let Ok(encoded) = reply_msg.encode() else {
                                        continue;
                                    };
                                    if !write_frame_worker(&mut stream, &encoded) {
                                        break;
                                    }
                                }
                            }
                            Err(_) => break,
                        }
                    }
                    worker_inner.connected.store(false, Ordering::Release);
                })
                .map_err(|e| invalid_op(format!("failed to spawn AT-SPI2 worker thread: {e}")))?;

            Ok(Self {
                inner,
                stream_shutdown: Some(stream_shutdown),
                worker: Some(worker),
            })
        }

        /// Returns `true` while the D-Bus socket and worker loop are alive.
        #[must_use]
        pub fn is_connected(&self) -> bool {
            self.inner.connected.load(Ordering::Acquire)
        }

        /// Returns the bus-assigned unique name (e.g. `":1.42"`), if connected.
        #[must_use]
        pub fn unique_name(&self) -> Option<String> {
            self.is_connected().then(|| self.inner.unique_name.clone())
        }

        /// Returns the acquired well-known bus name, if requested and acquired.
        #[must_use]
        pub fn bus_name(&self) -> Option<String> {
            self.is_connected()
                .then(|| self.inner.bus_name.clone())
                .flatten()
        }

        /// Returns the `(registry_bus_name, registry_object_path)` returned by
        /// `org.a11y.atspi.Socket.Embed`, if registered with `org.a11y.atspi.Registry`.
        #[must_use]
        pub fn embedded_parent(&self) -> Option<(String, String)> {
            self.is_connected()
                .then(|| self.inner.embedded_parent.clone())
                .flatten()
        }

        /// Decodes and incrementally merges an AccessKit v3 update into the exported tree.
        ///
        /// # Errors
        /// Returns [`FormaError::InvalidOperation`] on malformed payloads.
        pub fn apply_accesskit(&self, bytes: &[u8]) -> Result<(), FormaError> {
            let mut guard = self
                .inner
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            guard.apply_accesskit(bytes)
        }

        /// Seeds `elements` and `focus` from a pre-connect [`AtSpiTreeState`] snapshot,
        /// preserving the live bridge's `unique_name`, `next_serial`, `app_name`, and
        /// `pending_actions`.
        pub(crate) fn seed_elements_from(&self, tree: &AtSpiTreeState) {
            let mut guard = self
                .inner
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            guard.elements = tree.elements.clone();
            guard.focus = tree.focus;
        }

        /// Drains validated reverse semantic actions (`DoAction` / `GrabFocus`).
        #[must_use]
        pub fn take_semantic_actions(&self) -> Vec<(NodeId, AxAction)> {
            let mut guard = self
                .inner
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            guard.take_semantic_actions()
        }
    }
}

#[cfg(all(unix, not(target_env = "ohos"), feature = "linux-atspi"))]
pub use transport::AtSpiDbusBridge;
#[cfg(all(test, unix, not(target_env = "ohos"), feature = "linux-atspi"))]
use transport::parse_socket_embed_reply;

#[cfg(not(all(unix, not(target_env = "ohos"), feature = "linux-atspi")))]
mod stub {
    use forma_kernel::{FormaError, NodeId};
    use forma_runtime::{AxAction, capability_denied};

    use super::{AtSpiBridgeConfig, AtSpiTreeState, EXT};

    const REASON: &str = "AT-SPI2 D-Bus bridge requires unix target and feature linux-atspi";

    /// Stub AT-SPI2 D-Bus bridge on non-Unix targets or when feature `linux-atspi` is disabled.
    #[derive(Debug)]
    pub struct AtSpiDbusBridge;

    impl AtSpiDbusBridge {
        /// Stub connect returning [`FormaError::CapabilityDenied`].
        ///
        /// # Errors
        /// Always returns [`FormaError::CapabilityDenied`].
        pub fn connect_from_env(_config: AtSpiBridgeConfig) -> Result<Self, FormaError> {
            Err(capability_denied(EXT, REASON))
        }

        /// Stub connect returning [`FormaError::CapabilityDenied`].
        ///
        /// # Errors
        /// Always returns [`FormaError::CapabilityDenied`].
        pub fn connect_address(
            _address: &str,
            _config: AtSpiBridgeConfig,
        ) -> Result<Self, FormaError> {
            Err(capability_denied(EXT, REASON))
        }

        /// Always returns `false` on the stub bridge.
        #[must_use]
        pub fn is_connected(&self) -> bool {
            false
        }

        /// Always returns `None` on the stub bridge.
        #[must_use]
        pub fn unique_name(&self) -> Option<String> {
            None
        }

        /// Always returns `None` on the stub bridge.
        #[must_use]
        pub fn bus_name(&self) -> Option<String> {
            None
        }

        /// Always returns `None` on the stub bridge.
        #[must_use]
        pub fn embedded_parent(&self) -> Option<(String, String)> {
            None
        }

        /// Stub AccessKit update returning [`FormaError::CapabilityDenied`].
        ///
        /// # Errors
        /// Always returns [`FormaError::CapabilityDenied`].
        pub fn apply_accesskit(&self, _bytes: &[u8]) -> Result<(), FormaError> {
            Err(capability_denied(EXT, REASON))
        }

        /// No-op on the stub bridge.
        #[cfg_attr(not(feature = "linux-atspi"), allow(dead_code))]
        pub(crate) fn seed_elements_from(&self, _tree: &AtSpiTreeState) {}

        /// Always returns an empty action vector on the stub bridge.
        #[must_use]
        pub fn take_semantic_actions(&self) -> Vec<(NodeId, AxAction)> {
            Vec::new()
        }
    }
}

#[cfg(not(all(unix, not(target_env = "ohos"), feature = "linux-atspi")))]
pub use stub::AtSpiDbusBridge;

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use forma_kernel::{AccessibilityTree, AxStates, NodeId, Rect, Role};

    use super::*;

    fn pack_id(node: NodeId) -> u64 {
        (u64::from(node.index) << 32) | u64::from(node.generation)
    }

    #[cfg(all(unix, feature = "linux-atspi"))]
    fn button_v3_update(node: NodeId, name: &str, states: AxStates, rect: Rect) -> Vec<u8> {
        let mut tree = AccessibilityTree::default();
        tree.register(node, Role::Button, name).unwrap();
        tree.update_states(node, states).unwrap();
        tree.update_rect(node, rect).unwrap();
        if states.intersects(AxStates::FOCUSED) {
            tree.set_focus(Some(node)).unwrap();
        }
        let update = tree.take_tree_update().unwrap();
        forma_runtime::encode_tree_update(&update, &tree)
    }

    #[test]
    fn dbus_wire_roundtrips_endian_alignment_and_empty_arrays() {
        let msg = DbusMessage::method_call(
            7,
            Some("org.formaui.Test".to_owned()),
            ATSPI_ROOT_PATH,
            Some("org.example.Echo".to_owned()),
            "PingAll",
            "ybnqiuxtdsogva(so)a{sv}",
            vec![
                DbusValue::Byte(0xAB),
                DbusValue::Bool(true),
                DbusValue::Int16(-1234),
                DbusValue::Uint16(54321),
                DbusValue::Int32(-99999),
                DbusValue::Uint32(42),
                DbusValue::Int64(-123_456_789_012),
                DbusValue::Uint64(987_654_321_098),
                DbusValue::Double(1.25),
                DbusValue::String("提交".to_owned()),
                DbusValue::ObjectPath("/org/a11y/atspi/accessible/1".to_owned()),
                DbusValue::Signature("a(so)".to_owned()),
                DbusValue::Variant(Box::new(DbusValue::String("nested".to_owned()))),
                DbusValue::Array {
                    elem_sig: "(so)".to_owned(),
                    items: Vec::new(),
                },
                DbusValue::Array {
                    elem_sig: "{sv}".to_owned(),
                    items: vec![DbusValue::DictEntry(
                        Box::new(DbusValue::String("k".to_owned())),
                        Box::new(DbusValue::Variant(Box::new(DbusValue::Uint32(7)))),
                    )],
                },
            ],
        );
        let wire = msg.encode().expect("encode valid message");
        let decoded = DbusMessage::decode(&wire).expect("decode valid message");
        assert_eq!(decoded, msg);

        // Verify empty a(so) body alignment produces exact 4-byte post-length pad.
        let empty_arr = DbusMessage::method_return(
            1,
            1,
            None,
            "a(so)",
            vec![DbusValue::Array {
                elem_sig: "(so)".to_owned(),
                items: Vec::new(),
            }],
        );
        let arr_wire = empty_arr.encode().expect("encode empty a(so)");
        let body_len = u32::from_le_bytes(arr_wire[4..8].try_into().unwrap());
        assert_eq!(body_len, 8);
        let fields_len = u32::from_le_bytes(arr_wire[12..16].try_into().unwrap()) as usize;
        let body_start = (16 + fields_len).div_ceil(8) * 8;
        assert_eq!(&arr_wire[body_start..], &[0u8; 8]);
        assert_eq!(DbusMessage::decode(&arr_wire).unwrap(), empty_arr);

        // Big-endian ('B') minimal method return decode parity.
        let mut be = vec![
            b'B', 2, 0, 1, // endian, MethodReturn, flags, version
            0, 0, 0, 4, // body_len = 4
            0, 0, 0, 9, // serial = 9
            0, 0, 0, 15, // fields_len = 15 (reply_serial(8) + signature(7))
        ];
        // Field 5: REPLY_SERIAL = u(3)
        be.extend_from_slice(&[5, 1, b'u', 0, 0, 0, 0, 3]);
        // Field 8: SIGNATURE = g("i") -> variant sig "g\0", then value len=1, "i", "\0"
        be.extend_from_slice(&[8, 1, b'g', 0, 1, b'i', 0]);
        // Header end pad to 8 bytes (16 + 15 = 31 -> 32)
        be.push(0);
        // Body: i32(-42) in BE
        be.extend_from_slice(&(-42i32).to_be_bytes());
        let be_msg = DbusMessage::decode(&be).expect("decode BE frame");
        assert_eq!(be_msg.serial, 9);
        assert_eq!(be_msg.reply_serial, Some(3));
        assert_eq!(be_msg.body, vec![DbusValue::Int32(-42)]);
    }

    #[test]
    fn dbus_wire_rejects_malformed_headers_paths_bools_and_oversized_frames() {
        let mut bad_serial = [0u8; 16];
        bad_serial[0] = b'l';
        bad_serial[1] = 1;
        bad_serial[3] = 1;
        assert!(DbusMessage::frame_total_len(&bad_serial).is_err());

        let mut bad_version = bad_serial;
        bad_version[3] = 2;
        bad_version[8] = 1;
        assert!(DbusMessage::frame_total_len(&bad_version).is_err());

        for bad_type in [0u8, 5u8] {
            let mut hdr = bad_serial;
            hdr[1] = bad_type;
            hdr[8] = 1;
            assert!(DbusMessage::frame_total_len(&hdr).is_err());
        }

        let mut oversized_hdr = bad_serial;
        oversized_hdr[8] = 1;
        oversized_hdr[12..16].copy_from_slice(&(MAX_DBUS_HEADER_BYTES as u32 + 1).to_le_bytes());
        assert!(DbusMessage::frame_total_len(&oversized_hdr).is_err());

        let mut oversized_body = bad_serial;
        oversized_body[8] = 1;
        oversized_body[4..8].copy_from_slice(&(MAX_DBUS_MESSAGE_BYTES as u32).to_le_bytes());
        assert!(DbusMessage::frame_total_len(&oversized_body).is_err());

        let invalid_path =
            DbusMessage::method_call(1, None, "/bad//path", None, "Ping", "", Vec::new());
        assert!(invalid_path.encode().is_err());

        let sig_mismatch = DbusMessage::method_call(1, None, "/", None, "Ping", "i", Vec::new());
        assert!(sig_mismatch.encode().is_err());

        let unix_fd_msg =
            DbusMessage::method_call(1, None, "/", None, "Fd", "h", vec![DbusValue::Uint32(0)]);
        assert!(unix_fd_msg.encode().is_err());

        let deep_sig = format!(
            "{}{}",
            "(".repeat(MAX_DBUS_DEPTH + 1),
            ")".repeat(MAX_DBUS_DEPTH + 1)
        );
        let mut deep_val = DbusValue::Byte(0);
        for _ in 0..=MAX_DBUS_DEPTH {
            deep_val = DbusValue::Struct(vec![deep_val]);
        }
        let deep_msg =
            DbusMessage::method_call(1, None, "/", None, "Deep", deep_sig, vec![deep_val]);
        assert!(deep_msg.encode().is_err());

        let valid_bool = DbusMessage::method_return(1, 1, None, "b", vec![DbusValue::Bool(true)]);
        let mut bad_bool_wire = valid_bool.encode().unwrap();
        let len = bad_bool_wire.len();
        bad_bool_wire[len - 4..len].copy_from_slice(&2u32.to_le_bytes());
        assert!(DbusMessage::decode(&bad_bool_wire).is_err());

        let mut trailing = valid_bool.encode().unwrap();
        trailing.push(0);
        assert!(DbusMessage::decode(&trailing).is_err());

        let valid_str =
            DbusMessage::method_return(1, 1, None, "s", vec![DbusValue::String("ok".to_owned())]);
        let mut bad_utf8 = valid_str.encode().unwrap();
        let slen = bad_utf8.len();
        bad_utf8[slen - 3] = 0xFF;
        assert!(DbusMessage::decode(&bad_utf8).is_err());
    }

    #[test]
    fn dbus_address_parser_accepts_unix_path_and_rejects_unsupported_transports() {
        assert_eq!(
            parse_dbus_unix_path("unix:path=/tmp/dbus-abc,guid=1234").unwrap(),
            "/tmp/dbus-abc"
        );
        assert_eq!(
            parse_dbus_unix_path("unix:path=/tmp/dir%20one/bus.sock").unwrap(),
            "/tmp/dir one/bus.sock"
        );
        assert_eq!(
            parse_dbus_unix_path("tcp:host=127.0.0.1,port=1234;unix:path=/tmp/fallback.sock")
                .unwrap(),
            "/tmp/fallback.sock"
        );
        for bad in [
            "",
            "tcp:host=127.0.0.1,port=1234",
            "unix:abstract=/tmp/dbus-abs",
            "unix:path=",
            "unix:path=/tmp/bad%00.sock",
            "unix:path=/tmp/bad%2",
        ] {
            assert!(
                parse_dbus_unix_path(bad).is_err(),
                "expected reject for {bad:?}"
            );
        }
    }

    #[test]
    fn atspi_sasl_parser_handles_ok_data_rejected_and_uid_hex() {
        assert_eq!(encode_hex_ascii("1000"), "31303030");
        let status = "Name:\tforma\nUid:\t1000\t1001\t1000\t1000\nGid:\t1000\n";
        assert_eq!(
            parse_uid_from_proc_status(status),
            Some("31303031".to_owned())
        );
        assert_eq!(
            parse_sasl_line("OK 0123abcd\r\n"),
            SaslReply::Ok("0123abcd".to_owned())
        );
        assert_eq!(parse_sasl_line("DATA\r\n"), SaslReply::Data(String::new()));
        assert_eq!(
            parse_sasl_line("REJECTED EXTERNAL\r\n"),
            SaslReply::Rejected("EXTERNAL".to_owned())
        );
        assert_eq!(
            parse_sasl_line("ERROR bad\r\n"),
            SaslReply::Error("bad".to_owned())
        );
        assert!(matches!(
            parse_sasl_line("OKAY nope\r\n"),
            SaslReply::Unexpected(_)
        ));
    }

    #[test]
    fn atspi_role_interactivity_helper_matches_kernel_role() {
        let all = [
            Role::Button,
            Role::TextInput,
            Role::Switch,
            Role::Checkbox,
            Role::Radio,
            Role::Link,
            Role::Slider,
            Role::Tab,
            Role::TabPanel,
            Role::Dialog,
            Role::Image,
            Role::Text,
            Role::Heading,
            Role::List,
            Role::ListItem,
            Role::Navigation,
            Role::Generic,
            Role::ProgressBar,
            Role::Alert,
            Role::Menu,
            Role::MenuItem,
            Role::Tree,
            Role::Grid,
            Role::ComboBox,
            Role::Tooltip,
            Role::TabList,
            Role::Status,
        ];
        for role in all {
            assert_eq!(is_interactive_role_byte(role as u8), role.is_interactive());
        }
    }

    #[test]
    fn atspi_dispatch_maps_roles_states_actions_and_stale_nodes() {
        assert_eq!(map_role_to_atspi(Role::Status as u8), 54);
        assert_eq!(map_role_to_atspi(Role::Grid as u8), 55);
        assert_eq!(map_role_to_atspi(Role::Heading as u8), 83);
        assert_eq!(map_role_to_atspi(Role::Link as u8), 88);
        assert_eq!(map_role_to_atspi(Role::Navigation as u8), 110);
        assert_eq!(map_role_to_atspi(Role::Button as u8), 43);

        let st = map_states_to_atspi(
            Role::Button as u8,
            AxStates::MULTISELECTABLE.union(AxStates::PRESSED).bits(),
        );
        assert_ne!(st[0] & (1 << 18), 0, "MULTISELECTABLE bit 18");
        assert_ne!(st[0] & (1 << 20), 0, "PRESSED bit 20");
        assert_ne!(st[0] & (1 << 8), 0, "ENABLED bit 8");
        assert_ne!(st[0] & (1 << 11), 0, "FOCUSABLE bit 11");

        let btn = NodeId {
            index: 3,
            generation: 2,
        };
        let disabled_btn = NodeId {
            index: 4,
            generation: 1,
        };
        let mut tree = AccessibilityTree::default();
        tree.register(btn, Role::Button, "保存").unwrap();
        tree.update_rect(
            btn,
            Rect {
                x: 10.2,
                y: 20.6,
                width: 100.0,
                height: 40.0,
            },
        )
        .unwrap();
        tree.register(disabled_btn, Role::Button, "禁用").unwrap();
        tree.update_states(disabled_btn, AxStates::DISABLED)
            .unwrap();
        let update = tree.take_tree_update().unwrap();
        let v3 = forma_runtime::encode_tree_update(&update, &tree);

        let mut state = AtSpiTreeState::new("FormaTest");
        state.apply_accesskit(&v3).unwrap();

        let introspect = DbusMessage::method_call(
            1,
            None,
            ATSPI_ROOT_PATH,
            Some(IFACE_INTROSPECTABLE.to_owned()),
            "Introspect",
            "",
            Vec::new(),
        );
        let xml_reply = state.dispatch(&introspect).unwrap();
        assert_eq!(xml_reply.msg_type, DbusMessageType::MethodReturn);
        let xml = match &xml_reply.body[0] {
            DbusValue::String(s) => s.as_str(),
            other => panic!("unexpected xml body: {other:?}"),
        };
        assert!(xml.contains(IFACE_PEER));
        assert!(xml.contains(&format!("<node name=\"{}\"/>", pack_id(btn))));

        // Verify v4 GetAttributes + GetRelationSet exact AtspiRelationType constants (2,3,18,21).
        let lbl = NodeId {
            index: 30,
            generation: 1,
        };
        let ctrl = NodeId {
            index: 31,
            generation: 1,
        };
        let desc = NodeId {
            index: 32,
            generation: 1,
        };
        let err = NodeId {
            index: 33,
            generation: 1,
        };
        for (id, role, name) in [
            (lbl, Role::Text, "Label"),
            (ctrl, Role::TabPanel, "Panel"),
            (desc, Role::Text, "Desc"),
            (err, Role::Text, "Error"),
        ] {
            tree.register(id, role, name).unwrap();
        }
        tree.set_live_region(btn, Some(LiveRegion::Assertive));
        tree.set_relation(btn, AxRelation::LabelledBy, Some(lbl))
            .unwrap();
        tree.set_relation(btn, AxRelation::Controls, Some(ctrl))
            .unwrap();
        tree.set_relation(btn, AxRelation::DescribedBy, Some(desc))
            .unwrap();
        tree.set_relation(btn, AxRelation::ErrorMessage, Some(err))
            .unwrap();
        tree.set_agent_actions(
            btn,
            vec![forma_kernel::AxAgentAction {
                name: String::from("export"),
                description: String::from("Export CSV"),
                risk: RiskTier::ReadOnly,
            }],
        );
        let v4_meta = forma_runtime::encode_tree_update(&tree.take_tree_update().unwrap(), &tree);
        state.apply_accesskit(&v4_meta).unwrap();

        let attrs_call = DbusMessage::method_call(
            90,
            None,
            node_object_path(pack_id(btn)),
            Some(IFACE_ACCESSIBLE.to_owned()),
            "GetAttributes",
            "",
            Vec::new(),
        );
        let attrs_reply = state.dispatch(&attrs_call).unwrap();
        assert_eq!(attrs_reply.msg_type, DbusMessageType::MethodReturn);
        let DbusValue::Array {
            items: attr_items, ..
        } = &attrs_reply.body[0]
        else {
            panic!("expected a{{ss}}");
        };
        let attrs: std::collections::BTreeMap<String, String> = attr_items
            .iter()
            .filter_map(|e| match e {
                DbusValue::DictEntry(k, v) => match (k.as_ref(), v.as_ref()) {
                    (DbusValue::String(ks), DbusValue::String(vs)) => {
                        Some((ks.clone(), vs.clone()))
                    }
                    _ => None,
                },
                _ => None,
            })
            .collect();
        assert_eq!(attrs.get("live").map(String::as_str), Some("assertive"));
        assert_eq!(
            attrs.get("error-message").map(String::as_str),
            Some(node_object_path(pack_id(err)).as_str())
        );
        assert_eq!(
            attrs.get("agent-actions").map(String::as_str),
            Some("export:read_only")
        );

        let rel_call = DbusMessage::method_call(
            91,
            None,
            node_object_path(pack_id(btn)),
            Some(IFACE_ACCESSIBLE.to_owned()),
            "GetRelationSet",
            "",
            Vec::new(),
        );
        let rel_reply = state.dispatch(&rel_call).unwrap();
        assert_eq!(rel_reply.msg_type, DbusMessageType::MethodReturn);
        let DbusValue::Array {
            items: rel_items, ..
        } = &rel_reply.body[0]
        else {
            panic!("expected a(uao)");
        };
        let rels: Vec<(u32, String)> = rel_items
            .iter()
            .map(|item| match item {
                DbusValue::Struct(fields) => match (&fields[0], &fields[1]) {
                    (DbusValue::Uint32(ty), DbusValue::Array { items: paths, .. }) => {
                        let DbusValue::ObjectPath(p) = &paths[0] else {
                            panic!("expected object path");
                        };
                        (*ty, p.clone())
                    }
                    other => panic!("unexpected relation tuple: {other:?}"),
                },
                other => panic!("unexpected relation struct: {other:?}"),
            })
            .collect();
        assert_eq!(
            rels,
            vec![
                (18, node_object_path(pack_id(desc))),
                (21, node_object_path(pack_id(err))),
                (2, node_object_path(pack_id(lbl))),
                (3, node_object_path(pack_id(ctrl))),
            ]
        );

        let prop_get = DbusMessage::method_call(
            2,
            None,
            node_object_path(pack_id(btn)),
            Some(IFACE_PROPERTIES.to_owned()),
            "Get",
            "ss",
            vec![
                DbusValue::String(IFACE_ACCESSIBLE.to_owned()),
                DbusValue::String("Name".to_owned()),
            ],
        );
        assert_eq!(
            state.dispatch(&prop_get).unwrap().body,
            vec![DbusValue::Variant(Box::new(DbusValue::String(
                "保存".to_owned()
            )))]
        );

        let prop_get_all = DbusMessage::method_call(
            3,
            None,
            node_object_path(pack_id(btn)),
            Some(IFACE_PROPERTIES.to_owned()),
            "GetAll",
            "s",
            vec![DbusValue::String(IFACE_ACCESSIBLE.to_owned())],
        );
        assert_eq!(
            state.dispatch(&prop_get_all).unwrap().msg_type,
            DbusMessageType::MethodReturn
        );

        let prop_set = DbusMessage::method_call(
            4,
            None,
            node_object_path(pack_id(btn)),
            Some(IFACE_PROPERTIES.to_owned()),
            "Set",
            "ssv",
            vec![
                DbusValue::String(IFACE_ACCESSIBLE.to_owned()),
                DbusValue::String("Name".to_owned()),
                DbusValue::Variant(Box::new(DbusValue::String("x".to_owned()))),
            ],
        );
        assert_eq!(
            state.dispatch(&prop_set).unwrap().error_name.as_deref(),
            Some(ERR_PROPERTY_READ_ONLY)
        );

        let action_names = DbusMessage::method_call(
            40,
            None,
            node_object_path(pack_id(btn)),
            Some(IFACE_ACTION.to_owned()),
            "GetName",
            "i",
            vec![DbusValue::Int32(0)],
        );
        assert_eq!(
            state.dispatch(&action_names).unwrap().body,
            vec![DbusValue::String("press".to_owned())]
        );

        let get_actions = DbusMessage::method_call(
            41,
            None,
            node_object_path(pack_id(btn)),
            Some(IFACE_ACTION.to_owned()),
            "GetActions",
            "",
            Vec::new(),
        );
        assert_eq!(
            state.dispatch(&get_actions).unwrap().msg_type,
            DbusMessageType::MethodReturn
        );

        let extents = DbusMessage::method_call(
            42,
            None,
            node_object_path(pack_id(btn)),
            Some(IFACE_COMPONENT.to_owned()),
            "GetExtents",
            "u",
            vec![DbusValue::Uint32(0)],
        );
        assert_eq!(
            state.dispatch(&extents).unwrap().body,
            vec![DbusValue::Struct(vec![
                DbusValue::Int32(10),
                DbusValue::Int32(21),
                DbusValue::Int32(100),
                DbusValue::Int32(40),
            ])]
        );

        let contains = DbusMessage::method_call(
            43,
            None,
            node_object_path(pack_id(btn)),
            Some(IFACE_COMPONENT.to_owned()),
            "Contains",
            "iiu",
            vec![
                DbusValue::Int32(50),
                DbusValue::Int32(30),
                DbusValue::Uint32(0),
            ],
        );
        assert_eq!(
            state.dispatch(&contains).unwrap().body,
            vec![DbusValue::Bool(true)]
        );

        let disabled_act = DbusMessage::method_call(
            5,
            None,
            node_object_path(pack_id(disabled_btn)),
            Some(IFACE_ACTION.to_owned()),
            "DoAction",
            "i",
            vec![DbusValue::Int32(0)],
        );
        assert_eq!(
            state.dispatch(&disabled_act).unwrap().body,
            vec![DbusValue::Bool(false)]
        );
        let disabled_focus = DbusMessage::method_call(
            6,
            None,
            node_object_path(pack_id(disabled_btn)),
            Some(IFACE_COMPONENT.to_owned()),
            "GrabFocus",
            "",
            Vec::new(),
        );
        assert_eq!(
            state.dispatch(&disabled_focus).unwrap().body,
            vec![DbusValue::Bool(false)]
        );
        assert!(state.take_semantic_actions().is_empty());

        let mut no_reply = DbusMessage::method_call(
            7,
            None,
            ATSPI_ROOT_PATH,
            Some(IFACE_PEER.to_owned()),
            "Ping",
            "",
            Vec::new(),
        );
        no_reply.flags = DBUS_FLAG_NO_REPLY_EXPECTED;
        assert!(state.dispatch(&no_reply).is_none());

        let stale = DbusMessage::method_call(
            8,
            None,
            node_object_path(999_999),
            Some(IFACE_ACCESSIBLE.to_owned()),
            "GetRole",
            "",
            Vec::new(),
        );
        assert_eq!(
            state.dispatch(&stale).unwrap().error_name.as_deref(),
            Some(ERR_UNKNOWN_OBJECT)
        );

        // FIFO bounded at MAX_ATSPI_ACTION_QUEUE (256), drop-oldest.
        for s in 1..=(MAX_ATSPI_ACTION_QUEUE as u32 + 10) {
            let act = DbusMessage::method_call(
                100 + s,
                None,
                node_object_path(pack_id(btn)),
                Some(IFACE_ACTION.to_owned()),
                "DoAction",
                "i",
                vec![DbusValue::Int32(0)],
            );
            assert_eq!(
                state.dispatch(&act).unwrap().body,
                vec![DbusValue::Bool(true)]
            );
        }
        assert_eq!(state.take_semantic_actions().len(), MAX_ATSPI_ACTION_QUEUE);
    }

    #[cfg(all(unix, feature = "linux-atspi"))]
    mod live_tests {
        use std::collections::HashMap;
        use std::io::{ErrorKind, Read, Write};
        use std::os::unix::net::{UnixListener, UnixStream};
        use std::path::PathBuf;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
        use std::thread::{self, JoinHandle};
        use std::time::{Duration, Instant};

        use super::*;
        use crate::linux::dbus_wire::transport::{FrameReader, write_all_until};

        static SOCK_SEQ: AtomicU64 = AtomicU64::new(1);

        struct TempSockGuard(PathBuf);

        impl Drop for TempSockGuard {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }

        enum ClientPhase {
            NeedNul,
            SaslAuth,
            SaslData,
            SaslBegin,
            Active {
                unique_name: String,
                reader: FrameReader,
            },
        }

        struct RouterClient {
            stream: UnixStream,
            phase: ClientPhase,
            line_buf: Vec<u8>,
        }

        struct TestDbusRouter {
            _guard: TempSockGuard,
            address: String,
            shutdown: Arc<AtomicBool>,
            worker: Option<JoinHandle<()>>,
        }

        impl Drop for TestDbusRouter {
            fn drop(&mut self) {
                self.shutdown.store(true, Ordering::Release);
                if let Some(worker) = self.worker.take() {
                    let _ = worker.join();
                }
            }
        }

        fn emit_name_acquired(stream: &mut UnixStream, serial: u32, dest: &str, name: &str) {
            let sig = DbusMessage {
                msg_type: DbusMessageType::Signal,
                flags: 0,
                serial,
                path: Some("/org/freedesktop/DBus".to_owned()),
                interface: Some("org.freedesktop.DBus".to_owned()),
                member: Some("NameAcquired".to_owned()),
                error_name: None,
                reply_serial: None,
                destination: Some(dest.to_owned()),
                sender: Some("org.freedesktop.DBus".to_owned()),
                signature: "s".to_owned(),
                body: vec![DbusValue::String(name.to_owned())],
            };
            if let Ok(bytes) = sig.encode() {
                let _ = stream.write_all(&bytes);
            }
        }

        impl TestDbusRouter {
            fn start() -> Self {
                let seq = SOCK_SEQ.fetch_add(1, Ordering::Relaxed);
                let path = std::env::temp_dir()
                    .join(format!("forma-atspi-{}-{seq}.sock", std::process::id()));
                let _ = std::fs::remove_file(&path);
                let listener = UnixListener::bind(&path).expect("bind test dbus socket");
                listener.set_nonblocking(true).unwrap();
                let address = format!("unix:path={}", path.display());
                let shutdown = Arc::new(AtomicBool::new(false));
                let worker_shutdown = Arc::clone(&shutdown);

                let worker = thread::spawn(move || {
                    let mut clients: Vec<RouterClient> = Vec::new();
                    let mut owned_names: HashMap<String, String> = HashMap::new();
                    let mut next_client_id: u32 = 1;
                    let mut next_bus_serial: u32 = 1;
                    let mut alloc_serial = || {
                        let s = next_bus_serial;
                        next_bus_serial = next_bus_serial.wrapping_add(1).max(1);
                        s
                    };

                    while !worker_shutdown.load(Ordering::Acquire) {
                        while let Ok((stream, _)) = listener.accept() {
                            let _ = stream.set_nonblocking(true);
                            clients.push(RouterClient {
                                stream,
                                phase: ClientPhase::NeedNul,
                                line_buf: Vec::new(),
                            });
                        }

                        let mut dead = Vec::new();
                        let mut outbound: Vec<(String, u32, u8, String, Vec<u8>)> = Vec::new();

                        for (idx, client) in clients.iter_mut().enumerate() {
                            loop {
                                match &mut client.phase {
                                    ClientPhase::NeedNul => {
                                        let mut b = [0u8; 1];
                                        match client.stream.read(&mut b) {
                                            Ok(0) => {
                                                dead.push(idx);
                                                break;
                                            }
                                            Ok(_) if b[0] == 0 => {
                                                client.phase = ClientPhase::SaslAuth;
                                            }
                                            Ok(_) => {
                                                dead.push(idx);
                                                break;
                                            }
                                            Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                                            Err(_) => {
                                                dead.push(idx);
                                                break;
                                            }
                                        }
                                    }
                                    ClientPhase::SaslAuth
                                    | ClientPhase::SaslData
                                    | ClientPhase::SaslBegin => {
                                        let mut b = [0u8; 1];
                                        match client.stream.read(&mut b) {
                                            Ok(0) => {
                                                dead.push(idx);
                                                break;
                                            }
                                            Ok(_) => {
                                                client.line_buf.push(b[0]);
                                                if b[0] != b'\n' {
                                                    continue;
                                                }
                                                let line =
                                                    String::from_utf8_lossy(&client.line_buf)
                                                        .trim_end_matches(['\r', '\n'])
                                                        .to_owned();
                                                client.line_buf.clear();
                                                match client.phase {
                                                    ClientPhase::SaslAuth => {
                                                        if line.starts_with("AUTH EXTERNAL ") {
                                                            let _ = client.stream.write_all(
                                                                b"OK 0123456789abcdef0123456789abcdef\r\n",
                                                            );
                                                            client.phase = ClientPhase::SaslBegin;
                                                        } else if line == "AUTH EXTERNAL" {
                                                            let _ = client
                                                                .stream
                                                                .write_all(b"DATA\r\n");
                                                            client.phase = ClientPhase::SaslData;
                                                        } else {
                                                            let _ = client.stream.write_all(
                                                                b"REJECTED EXTERNAL\r\n",
                                                            );
                                                        }
                                                    }
                                                    ClientPhase::SaslData => {
                                                        if line.starts_with("DATA") {
                                                            let _ = client.stream.write_all(
                                                                b"OK 0123456789abcdef0123456789abcdef\r\n",
                                                            );
                                                            client.phase = ClientPhase::SaslBegin;
                                                        } else {
                                                            let _ = client.stream.write_all(
                                                                b"REJECTED EXTERNAL\r\n",
                                                            );
                                                        }
                                                    }
                                                    ClientPhase::SaslBegin if line == "BEGIN" => {
                                                        let unique = format!(":1.{next_client_id}");
                                                        next_client_id += 1;
                                                        client.phase = ClientPhase::Active {
                                                            unique_name: unique,
                                                            reader: FrameReader::new(),
                                                        };
                                                    }
                                                    _ => {}
                                                }
                                            }
                                            Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                                            Err(_) => {
                                                dead.push(idx);
                                                break;
                                            }
                                        }
                                    }
                                    ClientPhase::Active {
                                        unique_name,
                                        reader,
                                    } => match reader.poll_frame(&mut client.stream) {
                                        Ok(None) => break,
                                        Ok(Some(mut msg)) => {
                                            if msg.destination.as_deref()
                                                == Some("org.freedesktop.DBus")
                                            {
                                                match msg.member.as_deref() {
                                                    Some("Hello") => {
                                                        emit_name_acquired(
                                                            &mut client.stream,
                                                            alloc_serial(),
                                                            unique_name,
                                                            unique_name,
                                                        );
                                                        let mut reply = DbusMessage::method_return(
                                                            alloc_serial(),
                                                            msg.serial,
                                                            Some(unique_name.clone()),
                                                            "s",
                                                            vec![DbusValue::String(
                                                                unique_name.clone(),
                                                            )],
                                                        );
                                                        reply.sender =
                                                            Some("org.freedesktop.DBus".to_owned());
                                                        let _ = client
                                                            .stream
                                                            .write_all(&reply.encode().unwrap());
                                                    }
                                                    Some("RequestName") => {
                                                        if let [
                                                            DbusValue::String(req_name),
                                                            DbusValue::Uint32(_flags),
                                                        ] = msg.body.as_slice()
                                                        {
                                                            let code = match owned_names
                                                                .get(req_name)
                                                            {
                                                                Some(owner)
                                                                    if owner == unique_name =>
                                                                {
                                                                    DBUS_REQUEST_NAME_REPLY_ALREADY_OWNER
                                                                }
                                                                Some(_) => 3, // EXISTS
                                                                None => {
                                                                    owned_names.insert(
                                                                        req_name.clone(),
                                                                        unique_name.clone(),
                                                                    );
                                                                    emit_name_acquired(
                                                                        &mut client.stream,
                                                                        alloc_serial(),
                                                                        unique_name,
                                                                        req_name,
                                                                    );
                                                                    DBUS_REQUEST_NAME_REPLY_PRIMARY_OWNER
                                                                }
                                                            };
                                                            let mut reply =
                                                                DbusMessage::method_return(
                                                                    alloc_serial(),
                                                                    msg.serial,
                                                                    Some(unique_name.clone()),
                                                                    "u",
                                                                    vec![DbusValue::Uint32(code)],
                                                                );
                                                            reply.sender = Some(
                                                                "org.freedesktop.DBus".to_owned(),
                                                            );
                                                            let _ = client.stream.write_all(
                                                                &reply.encode().unwrap(),
                                                            );
                                                        }
                                                    }
                                                    _ => {}
                                                }
                                            } else if let Some(dest) = msg.destination.clone() {
                                                let target =
                                                    owned_names.get(&dest).cloned().unwrap_or(dest);
                                                msg.sender = Some(unique_name.clone());
                                                outbound.push((
                                                    unique_name.clone(),
                                                    msg.serial,
                                                    msg.flags,
                                                    target,
                                                    msg.encode().unwrap(),
                                                ));
                                            }
                                        }
                                        Err(_) => {
                                            dead.push(idx);
                                            break;
                                        }
                                    },
                                }
                            }
                        }

                        for (sender_name, req_serial, flags, dest, bytes) in outbound {
                            let mut delivered = false;
                            for client in &mut clients {
                                if let ClientPhase::Active { unique_name, .. } = &client.phase
                                    && *unique_name == dest
                                {
                                    let _ = client.stream.write_all(&bytes);
                                    delivered = true;
                                    break;
                                }
                            }
                            if !delivered && (flags & DBUS_FLAG_NO_REPLY_EXPECTED) == 0 {
                                let mut err = DbusMessage::error(
                                    alloc_serial(),
                                    req_serial,
                                    Some(sender_name.clone()),
                                    "org.freedesktop.DBus.Error.ServiceUnknown",
                                    format!("service not owned: {dest}"),
                                );
                                err.sender = Some("org.freedesktop.DBus".to_owned());
                                let err_bytes = err.encode().unwrap();
                                for client in &mut clients {
                                    if let ClientPhase::Active { unique_name, .. } = &client.phase
                                        && *unique_name == sender_name
                                    {
                                        let _ = client.stream.write_all(&err_bytes);
                                        break;
                                    }
                                }
                            }
                        }

                        for idx in dead.into_iter().rev() {
                            let removed = clients.remove(idx);
                            if let ClientPhase::Active { unique_name, .. } = removed.phase {
                                owned_names.retain(|_, owner| owner != &unique_name);
                            }
                        }

                        thread::sleep(Duration::from_millis(2));
                    }
                });

                Self {
                    _guard: TempSockGuard(path),
                    address,
                    shutdown,
                    worker: Some(worker),
                }
            }
        }

        struct TestRawClient {
            stream: UnixStream,
            reader: FrameReader,
            next_serial: u32,
        }

        impl TestRawClient {
            fn connect(address: &str) -> (Self, String) {
                let path = parse_dbus_unix_path(address).unwrap();
                let mut stream = UnixStream::connect(path).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_millis(100)))
                    .unwrap();
                stream
                    .set_write_timeout(Some(Duration::from_millis(500)))
                    .unwrap();
                let deadline = Instant::now() + Duration::from_secs(5);
                write_all_until(&mut stream, &[0u8], deadline, EXT).unwrap();
                write_all_until(&mut stream, b"AUTH EXTERNAL\r\n", deadline, EXT).unwrap();
                let mut buf = [0u8; 1];
                let mut line = Vec::new();
                loop {
                    stream.read_exact(&mut buf).unwrap();
                    line.push(buf[0]);
                    if buf[0] == b'\n' {
                        break;
                    }
                }
                assert!(String::from_utf8_lossy(&line).starts_with("DATA"));
                write_all_until(&mut stream, b"DATA 31303030\r\n", deadline, EXT).unwrap();
                line.clear();
                loop {
                    stream.read_exact(&mut buf).unwrap();
                    line.push(buf[0]);
                    if buf[0] == b'\n' {
                        break;
                    }
                }
                assert!(String::from_utf8_lossy(&line).starts_with("OK "));
                write_all_until(&mut stream, b"BEGIN\r\n", deadline, EXT).unwrap();

                let mut client = Self {
                    stream,
                    reader: FrameReader::new(),
                    next_serial: 1,
                };
                let reply = client.call(
                    "org.freedesktop.DBus",
                    "/org/freedesktop/DBus",
                    "org.freedesktop.DBus",
                    "Hello",
                    "",
                    Vec::new(),
                );
                let unique = match reply.body.as_slice() {
                    [DbusValue::String(s)] => s.clone(),
                    other => panic!("unexpected Hello reply: {other:?}"),
                };
                (client, unique)
            }

            fn call(
                &mut self,
                dest: &str,
                path: &str,
                iface: &str,
                member: &str,
                sig: &str,
                body: Vec<DbusValue>,
            ) -> DbusMessage {
                let serial = self.next_serial;
                self.next_serial += 1;
                let msg = DbusMessage::method_call(
                    serial,
                    Some(dest.to_owned()),
                    path,
                    Some(iface.to_owned()),
                    member,
                    sig,
                    body,
                );
                let bytes = msg.encode().unwrap();
                let deadline = Instant::now() + Duration::from_secs(3);
                write_all_until(&mut self.stream, &bytes, deadline, EXT).unwrap();
                loop {
                    assert!(Instant::now() < deadline, "timed out waiting for {member}");
                    if let Some(reply) = self.reader.poll_frame(&mut self.stream).unwrap()
                        && matches!(
                            reply.msg_type,
                            DbusMessageType::MethodReturn | DbusMessageType::Error
                        )
                        && reply.reply_serial == Some(serial)
                    {
                        return reply;
                    }
                }
            }
        }

        #[test]
        fn atspi_dbus_exposes_accessible_and_invokes_action() {
            let router = TestDbusRouter::start();
            let btn = NodeId {
                index: 1,
                generation: 1,
            };
            let v3 = button_v3_update(
                btn,
                "提交",
                AxStates::FOCUSED,
                Rect {
                    x: 10.0,
                    y: 20.0,
                    width: 120.0,
                    height: 40.0,
                },
            );
            let bus_name = "org.formaui.TestAtSpi";
            let bridge = AtSpiDbusBridge::connect_address(
                &router.address,
                AtSpiBridgeConfig::new().with_bus_name(Some(bus_name.to_owned())),
            )
            .expect("live bridge connect must succeed");
            bridge.apply_accesskit(&v3).unwrap();
            assert!(bridge.is_connected());
            assert_eq!(bridge.unique_name().as_deref(), Some(":1.1"));
            assert_eq!(bridge.bus_name().as_deref(), Some(bus_name));

            let (mut client, unique) = TestRawClient::connect(&router.address);
            assert_eq!(unique, ":1.2");

            let intro = client.call(
                bus_name,
                ATSPI_ROOT_PATH,
                IFACE_INTROSPECTABLE,
                "Introspect",
                "",
                Vec::new(),
            );
            let xml = match &intro.body[0] {
                DbusValue::String(s) => s,
                other => panic!("unexpected introspect: {other:?}"),
            };
            assert!(xml.contains(&pack_id(btn).to_string()));

            let children = client.call(
                bus_name,
                ATSPI_ROOT_PATH,
                IFACE_ACCESSIBLE,
                "GetChildren",
                "",
                Vec::new(),
            );
            let btn_path = match &children.body[0] {
                DbusValue::Array { items, .. } => match &items[0] {
                    DbusValue::Struct(fields) => match &fields[1] {
                        DbusValue::ObjectPath(p) => p.clone(),
                        other => panic!("unexpected path: {other:?}"),
                    },
                    other => panic!("unexpected struct: {other:?}"),
                },
                other => panic!("unexpected children: {other:?}"),
            };
            assert_eq!(btn_path, node_object_path(pack_id(btn)));

            let role = client.call(
                bus_name,
                &btn_path,
                IFACE_ACCESSIBLE,
                "GetRole",
                "",
                Vec::new(),
            );
            assert_eq!(role.body, vec![DbusValue::Uint32(43)]);

            let name = client.call(
                bus_name,
                &btn_path,
                IFACE_PROPERTIES,
                "Get",
                "ss",
                vec![
                    DbusValue::String(IFACE_ACCESSIBLE.to_owned()),
                    DbusValue::String("Name".to_owned()),
                ],
            );
            assert_eq!(
                name.body,
                vec![DbusValue::Variant(Box::new(DbusValue::String(
                    "提交".to_owned()
                )))]
            );

            let states = client.call(
                bus_name,
                &btn_path,
                IFACE_ACCESSIBLE,
                "GetState",
                "",
                Vec::new(),
            );
            let low = match &states.body[0] {
                DbusValue::Array { items, .. } => match items[0] {
                    DbusValue::Uint32(v) => v,
                    _ => panic!("unexpected state word"),
                },
                other => panic!("unexpected states: {other:?}"),
            };
            for bit in [
                ATSPI_STATE_ENABLED,
                ATSPI_STATE_FOCUSABLE,
                ATSPI_STATE_FOCUSED,
                ATSPI_STATE_SENSITIVE,
                ATSPI_STATE_SHOWING,
                ATSPI_STATE_VISIBLE,
            ] {
                assert_ne!(low & (1 << bit), 0, "expected state bit {bit}");
            }

            let extents = client.call(
                bus_name,
                &btn_path,
                IFACE_COMPONENT,
                "GetExtents",
                "u",
                vec![DbusValue::Uint32(0)],
            );
            assert_eq!(
                extents.body,
                vec![DbusValue::Struct(vec![
                    DbusValue::Int32(10),
                    DbusValue::Int32(20),
                    DbusValue::Int32(120),
                    DbusValue::Int32(40),
                ])]
            );

            let mut pressed = false;
            let do_ok = client.call(
                bus_name,
                &btn_path,
                IFACE_ACTION,
                "DoAction",
                "i",
                vec![DbusValue::Int32(0)],
            );
            assert_eq!(do_ok.body, vec![DbusValue::Bool(true)]);
            let actions = bridge.take_semantic_actions();
            assert_eq!(actions, vec![(btn, AxAction::Press)]);
            if actions == vec![(btn, AxAction::Press)] {
                pressed = true;
            }
            assert!(pressed);

            let do_bad = client.call(
                bus_name,
                &btn_path,
                IFACE_ACTION,
                "DoAction",
                "i",
                vec![DbusValue::Int32(99)],
            );
            assert_eq!(do_bad.body, vec![DbusValue::Bool(false)]);
            assert!(bridge.take_semantic_actions().is_empty());

            let stale = client.call(
                bus_name,
                &node_object_path(999_999),
                IFACE_ACCESSIBLE,
                "GetRole",
                "",
                Vec::new(),
            );
            assert_eq!(stale.msg_type, DbusMessageType::Error);
            assert_eq!(stale.error_name.as_deref(), Some(ERR_UNKNOWN_OBJECT));

            for bad_name in ["", "nodot", "org..bad", "org.1digit", "org.-dash"] {
                assert!(matches!(
                    AtSpiDbusBridge::connect_address(
                        &router.address,
                        AtSpiBridgeConfig::new().with_bus_name(Some(bad_name.to_owned())),
                    ),
                    Err(FormaError::InvalidOperation { .. })
                ));
            }
        }

        #[test]
        fn atspi_bridge_drop_unblocks_blocked_reader_promptly() {
            let router = TestDbusRouter::start();
            let bridge = AtSpiDbusBridge::connect_address(
                &router.address,
                AtSpiBridgeConfig::new().with_bus_name(Some("org.formaui.TestDrop".to_owned())),
            )
            .expect("connect drop bridge");
            assert!(bridge.is_connected());
            let start = Instant::now();
            drop(bridge);
            assert!(
                start.elapsed() < Duration::from_millis(500),
                "Drop took too long: {:?}",
                start.elapsed()
            );

            // Remote EOF disconnects cleanly.
            let router2 = TestDbusRouter::start();
            let bridge2 = AtSpiDbusBridge::connect_address(
                &router2.address,
                AtSpiBridgeConfig::new().with_bus_name(Some("org.formaui.TestEof".to_owned())),
            )
            .expect("connect eof bridge");
            assert!(bridge2.is_connected());
            drop(router2);
            let deadline = Instant::now() + Duration::from_secs(2);
            while bridge2.is_connected() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(10));
            }
            assert!(!bridge2.is_connected());
        }

        #[test]
        fn wayland_surface_atspi_wiring_applies_tree_and_drains_actions() {
            let router = TestDbusRouter::start();
            let btn = NodeId {
                index: 5,
                generation: 3,
            };
            let v3 = button_v3_update(
                btn,
                "确认",
                AxStates::FOCUSED,
                Rect {
                    x: 4.0,
                    y: 8.0,
                    width: 80.0,
                    height: 32.0,
                },
            );
            let mut surface = crate::linux::WaylandWindowSurface::new();
            // Pre-connect apply_accesskit must be preserved once the bridge connects.
            surface.apply_accesskit(&v3).unwrap();
            surface.connect_atspi_with(&router.address).unwrap();
            assert!(surface.is_atspi_connected());

            let (mut client, _) = TestRawClient::connect(&router.address);
            let reply = client.call(
                DEFAULT_ATSPI_BUS_NAME,
                &node_object_path(pack_id(btn)),
                IFACE_ACTION,
                "DoAction",
                "i",
                vec![DbusValue::Int32(0)],
            );
            assert_eq!(reply.body, vec![DbusValue::Bool(true)]);
            assert_eq!(
                surface.take_semantic_actions(),
                vec![(btn, AxAction::Press)]
            );
        }

        #[test]
        fn atspi_socket_embed_registers() {
            let require_live = std::env::var("FORMA_REQUIRE_LIVE_ATSPI").as_deref() == Ok("1");
            if require_live {
                let atspi_addr = std::env::var("AT_SPI_BUS_ADDRESS")
                    .ok()
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        std::env::var("DBUS_SESSION_BUS_ADDRESS")
                            .ok()
                            .filter(|s| !s.is_empty())
                            .map(|sess| {
                                let (mut c, _) = TestRawClient::connect(&sess);
                                let reply = c.call(
                                    "org.a11y.Bus",
                                    "/org/a11y/bus",
                                    "org.a11y.Bus",
                                    "GetAddress",
                                    "",
                                    Vec::new(),
                                );
                                match reply.body.as_slice() {
                                    [DbusValue::String(s)] => s.clone(),
                                    other => panic!("unexpected org.a11y.Bus.GetAddress: {other:?}"),
                                }
                            })
                    })
                    .expect(
                        "FORMA_REQUIRE_LIVE_ATSPI=1 requires AT_SPI_BUS_ADDRESS or DBUS_SESSION_BUS_ADDRESS",
                    );
                let bus_name = format!("org.formaui.EmbedE2E.P{}", std::process::id());
                let bridge = AtSpiDbusBridge::connect_address(
                    &atspi_addr,
                    AtSpiBridgeConfig::new()
                        .with_bus_name(Some(bus_name))
                        .with_require_registry_embed(true),
                )
                .expect("live Socket.Embed connect must succeed");
                let (reg_bus, reg_path) = bridge
                    .embedded_parent()
                    .expect("Socket.Embed must populate embedded_parent");
                assert!(!reg_bus.is_empty());
                assert!(reg_path.starts_with('/'));

                let my_unique = bridge.unique_name().expect("unique name");
                let (mut inspector, _) = TestRawClient::connect(&atspi_addr);
                let children = inspector.call(
                    ATSPI_REGISTRY_BUS_NAME,
                    ATSPI_ROOT_PATH,
                    IFACE_ACCESSIBLE,
                    "GetChildren",
                    "",
                    Vec::new(),
                );
                assert_eq!(children.msg_type, DbusMessageType::MethodReturn);
                let found = match &children.body[0] {
                    DbusValue::Array { items, .. } => items.iter().any(|item| {
                        matches!(
                            item,
                            DbusValue::Struct(fields)
                                if matches!(
                                    fields.as_slice(),
                                    [DbusValue::String(b), DbusValue::ObjectPath(p)]
                                        if b == &my_unique && p == ATSPI_ROOT_PATH
                                )
                        )
                    }),
                    other => panic!("unexpected Registry GetChildren: {other:?}"),
                };
                assert!(
                    found,
                    "Registry GetChildren did not contain ({my_unique}, {ATSPI_ROOT_PATH})"
                );
                return;
            }

            // Pure-Rust mock org.a11y.atspi.Registry peer on TestDbusRouter (Podman lacks dbus-run-session).
            let router = TestDbusRouter::start();
            let (mut registry, reg_unique) = TestRawClient::connect(&router.address);
            let req = registry.call(
                "org.freedesktop.DBus",
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus",
                "RequestName",
                "su",
                vec![
                    DbusValue::String(ATSPI_REGISTRY_BUS_NAME.to_owned()),
                    DbusValue::Uint32(DBUS_NAME_FLAG_DO_NOT_QUEUE),
                ],
            );
            assert_eq!(
                req.body,
                vec![DbusValue::Uint32(DBUS_REQUEST_NAME_REPLY_PRIMARY_OWNER)]
            );
            let reg_stop = Arc::new(AtomicBool::new(false));
            let reg_stop_bg = Arc::clone(&reg_stop);
            let embedded_seen = Arc::new(std::sync::Mutex::new(Vec::<(String, String)>::new()));
            let embedded_bg = Arc::clone(&embedded_seen);
            let reg_unique_bg = reg_unique.clone();
            let callback_role = Arc::new(std::sync::Mutex::new(None::<u32>));
            let callback_role_bg = Arc::clone(&callback_role);
            let reg_thread = thread::spawn(move || {
                let mut children: Vec<(String, String)> = Vec::new();
                let mut next_serial: u32 = 100;
                while !reg_stop_bg.load(Ordering::Acquire) {
                    let msg = match registry.reader.poll_frame(&mut registry.stream) {
                        Ok(Some(m)) => m,
                        Ok(None) => continue,
                        Err(_) => break,
                    };
                    if msg.msg_type != DbusMessageType::MethodCall {
                        continue;
                    }
                    let reply = match (msg.interface.as_deref(), msg.member.as_deref()) {
                        (Some(IFACE_SOCKET), Some("Embed")) => {
                            assert_eq!(msg.signature, "(so)");
                            let [DbusValue::Struct(fields)] = msg.body.as_slice() else {
                                panic!("expected Embed struct");
                            };
                            let [DbusValue::String(app_bus), DbusValue::ObjectPath(app_root)] =
                                fields.as_slice()
                            else {
                                panic!("expected Embed (so)");
                            };
                            // Simulate synchronous at-spi2-registryd callback BEFORE replying to Embed.
                            let cb_serial = next_serial;
                            next_serial += 1;
                            let cb = DbusMessage::method_call(
                                cb_serial,
                                Some(app_bus.clone()),
                                ATSPI_ROOT_PATH,
                                Some(IFACE_ACCESSIBLE.to_owned()),
                                "GetRole",
                                "",
                                Vec::new(),
                            );
                            let deadline = Instant::now() + Duration::from_secs(2);
                            write_all_until(
                                &mut registry.stream,
                                &cb.encode().unwrap(),
                                deadline,
                                EXT,
                            )
                            .unwrap();
                            let cb_reply = loop {
                                assert!(
                                    Instant::now() < deadline,
                                    "deadlock waiting for callback reply during Socket.Embed"
                                );
                                if let Some(frame) =
                                    registry.reader.poll_frame(&mut registry.stream).unwrap()
                                    && frame.reply_serial == Some(cb_serial)
                                {
                                    break frame;
                                }
                            };
                            assert_eq!(cb_reply.msg_type, DbusMessageType::MethodReturn);
                            if let [DbusValue::Uint32(role)] = cb_reply.body.as_slice() {
                                *callback_role_bg.lock().unwrap() = Some(*role);
                            }

                            children.push((app_bus.clone(), app_root.clone()));
                            embedded_bg
                                .lock()
                                .unwrap()
                                .push((app_bus.clone(), app_root.clone()));
                            DbusMessage::method_return(
                                next_serial,
                                msg.serial,
                                msg.sender.clone(),
                                "(so)",
                                vec![DbusValue::Struct(vec![
                                    DbusValue::String(reg_unique_bg.clone()),
                                    DbusValue::ObjectPath(ATSPI_ROOT_PATH.to_owned()),
                                ])],
                            )
                        }
                        (Some(IFACE_ACCESSIBLE), Some("GetChildren")) => {
                            let items = children
                                .iter()
                                .map(|(b, p)| {
                                    DbusValue::Struct(vec![
                                        DbusValue::String(b.clone()),
                                        DbusValue::ObjectPath(p.clone()),
                                    ])
                                })
                                .collect();
                            DbusMessage::method_return(
                                next_serial,
                                msg.serial,
                                msg.sender.clone(),
                                "a(so)",
                                vec![DbusValue::Array {
                                    elem_sig: "(so)".to_owned(),
                                    items,
                                }],
                            )
                        }
                        _ => DbusMessage::error(
                            next_serial,
                            msg.serial,
                            msg.sender.clone(),
                            ERR_UNKNOWN_METHOD,
                            "unexpected call",
                        ),
                    };
                    next_serial += 1;
                    let deadline = Instant::now() + Duration::from_secs(2);
                    let _ = write_all_until(
                        &mut registry.stream,
                        &reply.encode().unwrap(),
                        deadline,
                        EXT,
                    );
                }
            });

            let btn = NodeId {
                index: 7,
                generation: 1,
            };
            let v4 = button_v3_update(
                btn,
                "Discoverable",
                AxStates::FOCUSED,
                Rect {
                    x: 1.0,
                    y: 2.0,
                    width: 40.0,
                    height: 20.0,
                },
            );
            let bridge = AtSpiDbusBridge::connect_address(
                &router.address,
                AtSpiBridgeConfig::new()
                    .with_bus_name(Some("org.formaui.TestEmbed".to_owned()))
                    .with_require_registry_embed(true),
            )
            .expect("connect with Socket.Embed");
            bridge.apply_accesskit(&v4).unwrap();
            let my_unique = bridge.unique_name().unwrap();
            assert_eq!(
                bridge.embedded_parent(),
                Some((reg_unique.clone(), ATSPI_ROOT_PATH.to_owned()))
            );
            assert_eq!(
                *embedded_seen.lock().unwrap(),
                vec![(my_unique.clone(), ATSPI_ROOT_PATH.to_owned())]
            );
            assert_eq!(*callback_role.lock().unwrap(), Some(ATSPI_ROLE_APPLICATION));

            // Verify Registry GetChildren discovers our root, and our root Parent points back to Registry.
            let (mut inspector, _) = TestRawClient::connect(&router.address);
            let reg_children = inspector.call(
                ATSPI_REGISTRY_BUS_NAME,
                ATSPI_ROOT_PATH,
                IFACE_ACCESSIBLE,
                "GetChildren",
                "",
                Vec::new(),
            );
            let DbusValue::Array { items, .. } = &reg_children.body[0] else {
                panic!("expected a(so)");
            };
            assert_eq!(
                items,
                &vec![DbusValue::Struct(vec![
                    DbusValue::String(my_unique.clone()),
                    DbusValue::ObjectPath(ATSPI_ROOT_PATH.to_owned()),
                ])]
            );
            let parent = inspector.call(
                &my_unique,
                ATSPI_ROOT_PATH,
                IFACE_PROPERTIES,
                "Get",
                "ss",
                vec![
                    DbusValue::String(IFACE_ACCESSIBLE.to_owned()),
                    DbusValue::String("Parent".to_owned()),
                ],
            );
            assert_eq!(
                parent.body,
                vec![DbusValue::Variant(Box::new(DbusValue::Struct(vec![
                    DbusValue::String(reg_unique),
                    DbusValue::ObjectPath(ATSPI_ROOT_PATH.to_owned()),
                ])))]
            );

            drop(bridge);
            reg_stop.store(true, Ordering::Release);
            let _ = reg_thread.join();

            // Malformed Socket.Embed replies (including invalid bus names & paths) MUST fail closed.
            for bad_reply in [
                DbusMessage::method_return(
                    1,
                    1,
                    None,
                    "s",
                    vec![DbusValue::String("not-a-struct".to_owned())],
                ),
                DbusMessage::method_return(
                    1,
                    1,
                    None,
                    "(so)",
                    vec![DbusValue::Struct(vec![
                        DbusValue::String("".to_owned()),
                        DbusValue::ObjectPath(ATSPI_ROOT_PATH.to_owned()),
                    ])],
                ),
                DbusMessage::method_return(
                    1,
                    1,
                    None,
                    "(so)",
                    vec![DbusValue::Struct(vec![
                        DbusValue::String("bad bus name".to_owned()),
                        DbusValue::ObjectPath(ATSPI_ROOT_PATH.to_owned()),
                    ])],
                ),
                DbusMessage::method_return(
                    1,
                    1,
                    None,
                    "(so)",
                    vec![DbusValue::Struct(vec![
                        DbusValue::String("nodot".to_owned()),
                        DbusValue::ObjectPath(ATSPI_ROOT_PATH.to_owned()),
                    ])],
                ),
                DbusMessage::method_return(
                    1,
                    1,
                    None,
                    "(so)",
                    vec![DbusValue::Struct(vec![
                        DbusValue::String(":bad".to_owned()),
                        DbusValue::ObjectPath(ATSPI_ROOT_PATH.to_owned()),
                    ])],
                ),
            ] {
                assert!(
                    matches!(
                        parse_socket_embed_reply(&bad_reply),
                        Err(FormaError::CapabilityDenied { .. })
                    ),
                    "expected parse_socket_embed_reply to reject {bad_reply:?}"
                );
            }

            // Absent org.a11y.atspi.Registry: optional succeeds honestly (Parent = NULL), required fails.
            let bare_router = TestDbusRouter::start();
            let opt_bridge = AtSpiDbusBridge::connect_address(
                &bare_router.address,
                AtSpiBridgeConfig::new()
                    .with_bus_name(Some("org.formaui.TestOptEmbed".to_owned()))
                    .with_require_registry_embed(false),
            )
            .expect("optional embed must succeed when registry daemon is absent");
            assert_eq!(opt_bridge.embedded_parent(), None);
            let opt_unique = opt_bridge.unique_name().unwrap();
            let (mut bare_inspector, _) = TestRawClient::connect(&bare_router.address);
            let opt_parent = bare_inspector.call(
                &opt_unique,
                ATSPI_ROOT_PATH,
                IFACE_PROPERTIES,
                "Get",
                "ss",
                vec![
                    DbusValue::String(IFACE_ACCESSIBLE.to_owned()),
                    DbusValue::String("Parent".to_owned()),
                ],
            );
            assert_eq!(
                opt_parent.body,
                vec![DbusValue::Variant(Box::new(DbusValue::Struct(vec![
                    DbusValue::String(String::new()),
                    DbusValue::ObjectPath(ATSPI_NULL_PATH.to_owned()),
                ])))]
            );
            assert!(matches!(
                AtSpiDbusBridge::connect_address(
                    &bare_router.address,
                    AtSpiBridgeConfig::new()
                        .with_bus_name(Some("org.formaui.TestReqEmbed".to_owned()))
                        .with_require_registry_embed(true),
                ),
                Err(FormaError::CapabilityDenied { .. })
            ));
            drop(opt_bridge);

            // Live wire malformed Embed reply (invalid bus name) causes connect_address to fail closed.
            let bad_router = TestDbusRouter::start();
            let (mut bad_reg, _) = TestRawClient::connect(&bad_router.address);
            let req = bad_reg.call(
                "org.freedesktop.DBus",
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus",
                "RequestName",
                "su",
                vec![
                    DbusValue::String(ATSPI_REGISTRY_BUS_NAME.to_owned()),
                    DbusValue::Uint32(DBUS_NAME_FLAG_DO_NOT_QUEUE),
                ],
            );
            assert_eq!(
                req.body,
                vec![DbusValue::Uint32(DBUS_REQUEST_NAME_REPLY_PRIMARY_OWNER)]
            );
            let bad_stop = Arc::new(AtomicBool::new(false));
            let bad_stop_bg = Arc::clone(&bad_stop);
            let bad_thread = thread::spawn(move || {
                while !bad_stop_bg.load(Ordering::Acquire) {
                    if let Ok(Some(msg)) = bad_reg.reader.poll_frame(&mut bad_reg.stream)
                        && msg.msg_type == DbusMessageType::MethodCall
                    {
                        let reply = DbusMessage::method_return(
                            1,
                            msg.serial,
                            msg.sender.clone(),
                            "(so)",
                            vec![DbusValue::Struct(vec![
                                DbusValue::String("not valid bus".to_owned()),
                                DbusValue::ObjectPath(ATSPI_ROOT_PATH.to_owned()),
                            ])],
                        );
                        let deadline = Instant::now() + Duration::from_secs(2);
                        let _ = write_all_until(
                            &mut bad_reg.stream,
                            &reply.encode().unwrap(),
                            deadline,
                            EXT,
                        );
                        break;
                    }
                }
            });
            assert!(matches!(
                AtSpiDbusBridge::connect_address(
                    &bad_router.address,
                    AtSpiBridgeConfig::new()
                        .with_bus_name(Some("org.formaui.TestBadEmbed".to_owned()))
                        .with_require_registry_embed(false),
                ),
                Err(FormaError::CapabilityDenied { .. })
            ));
            bad_stop.store(true, Ordering::Release);
            let _ = bad_thread.join();
        }
    }
}
