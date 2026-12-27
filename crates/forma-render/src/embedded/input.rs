//! Rotary encoder and D-pad keypad state machine for embedded HMIs.

/// Hardware rotary encoder event.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum RotaryEvent {
    /// Clockwise rotation by `u16` detents.
    Cw(u16),
    /// Counter-clockwise rotation by `u16` detents.
    Ccw(u16),
    /// Push-button pressed.
    Press,
    /// Push-button released.
    Release,
    /// Push-button long-pressed (toggles focus vs. value adjust mode).
    LongPress,
}

/// Hardware D-pad / keypad button.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum KeypadKey {
    /// Up directional key.
    Up,
    /// Down directional key.
    Down,
    /// Left directional key.
    Left,
    /// Right directional key.
    Right,
    /// Confirm / activate key.
    Ok,
    /// Back / cancel key.
    Back,
}

/// Active interaction mode for [`EmbeddedInputMapper`].
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum EmbeddedInputMode {
    /// Rotation and directional keys move focus between widgets.
    #[default]
    FocusNavigation,
    /// Rotation and directional keys increment or decrement the focused value.
    ValueAdjust,
}

/// Semantic UI action emitted by [`EmbeddedInputMapper`].
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum EmbeddedAction {
    /// Advance focus to the next focusable control.
    FocusNext,
    /// Move focus to the previous focusable control.
    FocusPrev,
    /// Activate / confirm the focused control.
    Activate,
    /// Cancel / navigate back.
    Cancel,
    /// Increment the focused value by the given step count.
    Increment(i32),
    /// Decrement the focused value by the given step count.
    Decrement(i32),
    /// Toggle between [`EmbeddedInputMode::FocusNavigation`] and [`EmbeddedInputMode::ValueAdjust`].
    ToggleAdjustMode,
}

/// Translates rotary encoder and keypad events into semantic [`EmbeddedAction`]s.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct EmbeddedInputMapper {
    mode: EmbeddedInputMode,
}

impl EmbeddedInputMapper {
    /// Creates a new mapper starting in [`EmbeddedInputMode::FocusNavigation`].
    #[must_use]
    pub const fn new() -> Self {
        Self {
            mode: EmbeddedInputMode::FocusNavigation,
        }
    }

    /// Returns the current input mode.
    #[must_use]
    pub const fn mode(&self) -> EmbeddedInputMode {
        self.mode
    }

    /// Explicitly sets the input mode.
    pub fn set_mode(&mut self, mode: EmbeddedInputMode) {
        self.mode = mode;
    }

    /// Translates a [`RotaryEvent`] into an optional [`EmbeddedAction`].
    pub fn on_rotary(&mut self, event: RotaryEvent) -> Option<EmbeddedAction> {
        match event {
            RotaryEvent::Cw(0) | RotaryEvent::Ccw(0) | RotaryEvent::Release => None,
            RotaryEvent::Cw(n) => match self.mode {
                EmbeddedInputMode::FocusNavigation => Some(EmbeddedAction::FocusNext),
                EmbeddedInputMode::ValueAdjust => Some(EmbeddedAction::Increment(i32::from(n))),
            },
            RotaryEvent::Ccw(n) => match self.mode {
                EmbeddedInputMode::FocusNavigation => Some(EmbeddedAction::FocusPrev),
                EmbeddedInputMode::ValueAdjust => Some(EmbeddedAction::Decrement(i32::from(n))),
            },
            RotaryEvent::Press => Some(EmbeddedAction::Activate),
            RotaryEvent::LongPress => {
                self.mode = match self.mode {
                    EmbeddedInputMode::FocusNavigation => EmbeddedInputMode::ValueAdjust,
                    EmbeddedInputMode::ValueAdjust => EmbeddedInputMode::FocusNavigation,
                };
                Some(EmbeddedAction::ToggleAdjustMode)
            }
        }
    }

    /// Translates a [`KeypadKey`] press into an optional [`EmbeddedAction`].
    pub fn on_key(&mut self, key: KeypadKey) -> Option<EmbeddedAction> {
        match key {
            KeypadKey::Up | KeypadKey::Left => match self.mode {
                EmbeddedInputMode::FocusNavigation => Some(EmbeddedAction::FocusPrev),
                EmbeddedInputMode::ValueAdjust => Some(EmbeddedAction::Decrement(1)),
            },
            KeypadKey::Down | KeypadKey::Right => match self.mode {
                EmbeddedInputMode::FocusNavigation => Some(EmbeddedAction::FocusNext),
                EmbeddedInputMode::ValueAdjust => Some(EmbeddedAction::Increment(1)),
            },
            KeypadKey::Ok => Some(EmbeddedAction::Activate),
            KeypadKey::Back => {
                if self.mode == EmbeddedInputMode::ValueAdjust {
                    self.mode = EmbeddedInputMode::FocusNavigation;
                }
                Some(EmbeddedAction::Cancel)
            }
        }
    }
}
