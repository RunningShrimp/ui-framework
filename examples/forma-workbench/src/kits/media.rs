//! Tier 3 Media / RTC Studio recipe kit (`ADR-021` / Scenario 8):
//! `TransportControls`, `VolumeControl`, `VideoTile`, `ParticipantGrid`,
//! `CallControlBar`, `SubtitleOverlay`.

use forma_design::dlp::DefaultPack;
use forma_design::tokens_to_resolved;
use forma_kernel::{ColorRole, Role, Stroke};
use forma_rust_dsl::prelude::{
    Avatar, Badge, BadgeTone, Direction, Element, ProgressBar, Text, View,
};
use forma_rust_dsl::{Align, Justify};

/// Media transport button strip (Prev / Play-Pause / Next / Rate / Loop).
#[derive(Clone, Debug)]
pub struct TransportControls {
    /// Whether playback is currently active.
    pub playing: bool,
    /// Playback rate label (e.g. `"1.0x"`).
    pub rate: String,
    /// Whether loop mode is enabled.
    pub looping: bool,
    /// Action prefix (`"{prefix}:prev"`, `"{prefix}:play"`, `"{prefix}:next"`, `"{prefix}:rate"`, `"{prefix}:loop"`).
    pub action_prefix: String,
}

impl TransportControls {
    /// Create media transport controls.
    #[must_use]
    pub fn new(
        playing: bool,
        rate: impl Into<String>,
        looping: bool,
        prefix: impl Into<String>,
    ) -> Self {
        Self {
            playing,
            rate: rate.into(),
            looping,
            action_prefix: prefix.into(),
        }
    }

    /// Render the transport button bar.
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let pill = |text: &str, name: &str, act: String, accent: bool| {
            Element::new(Role::Button, name)
                .height(32.0)
                .padding_xy(10.0, 4.0)
                .align(Align::Center)
                .justify(Justify::Center)
                .radii([8.0; 4])
                .fill_role(if accent {
                    ColorRole::Accent
                } else {
                    ColorRole::Elevated
                })
                .border(Stroke {
                    width: 1.0,
                    color: tokens.colors.border,
                })
                .action(act)
                .push(Text::caption(text).color_role(if accent {
                    ColorRole::OnAccent
                } else {
                    ColorRole::Text
                }))
        };

        Element::row(6.0)
            .align(Align::Center)
            .push(pill(
                "Prev",
                "Previous track",
                format!("{}:prev", self.action_prefix),
                false,
            ))
            .push(pill(
                if self.playing { "Pause" } else { "Play" },
                if self.playing {
                    "Pause playback"
                } else {
                    "Start playback"
                },
                format!("{}:play", self.action_prefix),
                true,
            ))
            .push(pill(
                "Next",
                "Next track",
                format!("{}:next", self.action_prefix),
                false,
            ))
            .push(pill(
                &self.rate,
                "Cycle playback speed",
                format!("{}:rate", self.action_prefix),
                false,
            ))
            .push(pill(
                "Loop",
                "Toggle loop mode",
                format!("{}:loop", self.action_prefix),
                self.looping,
            ))
    }
}

impl From<TransportControls> for View {
    fn from(value: TransportControls) -> Self {
        View::Element(value.to_element())
    }
}

/// Mute toggle + compact horizontal volume bar.
#[derive(Clone, Debug)]
pub struct VolumeControl {
    /// Whether audio output is muted.
    pub muted: bool,
    /// Normalized volume `[0.0, 1.0]`.
    pub volume: f32,
    /// Action name for toggling mute.
    pub mute_action: String,
}

impl VolumeControl {
    /// Create a volume control strip.
    #[must_use]
    pub fn new(muted: bool, volume: f32, mute_action: impl Into<String>) -> Self {
        Self {
            muted,
            volume: volume.clamp(0.0, 1.0),
            mute_action: mute_action.into(),
        }
    }

    /// Render the mute toggle and volume progress bar.
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let shown = if self.muted { 0.0 } else { self.volume };
        Element::row(8.0)
            .align(Align::Center)
            .push(
                Element::new(
                    Role::Button,
                    if self.muted {
                        "Unmute audio"
                    } else {
                        "Mute audio"
                    },
                )
                .height(30.0)
                .padding_xy(10.0, 4.0)
                .align(Align::Center)
                .justify(Justify::Center)
                .radii([6.0; 4])
                .fill_role(if self.muted {
                    ColorRole::Danger
                } else {
                    ColorRole::Elevated
                })
                .border(Stroke {
                    width: 1.0,
                    color: tokens.colors.border,
                })
                .action(self.mute_action.clone())
                .push(
                    Text::caption(if self.muted { "Muted" } else { "Vol" }).color_role(
                        if self.muted {
                            ColorRole::OnAccent
                        } else {
                            ColorRole::Text
                        },
                    ),
                ),
            )
            .push(
                ProgressBar::new("Volume level", shown)
                    .width(100.0)
                    .height(8.0)
                    .show_label(true),
            )
    }
}

impl From<VolumeControl> for View {
    fn from(value: VolumeControl) -> Self {
        View::Element(value.to_element())
    }
}

/// Single participant tile inside a [`ParticipantGrid`].
#[derive(Clone, Debug)]
pub struct VideoTile {
    /// Participant display name.
    pub name: String,
    /// Optional role label (e.g. `"Host"`).
    pub role_label: String,
    /// Highlights tile border with `ColorRole::Accent` when speaking.
    pub speaking: bool,
    /// Shows muted badge when true.
    pub muted: bool,
}

impl VideoTile {
    /// Create a participant video tile.
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        role_label: impl Into<String>,
        speaking: bool,
        muted: bool,
    ) -> Self {
        Self {
            name: name.into(),
            role_label: role_label.into(),
            speaking,
            muted,
        }
    }

    /// Render the tile element.
    #[must_use]
    pub fn to_element(&self, width: f32) -> Element {
        let tokens = DefaultPack.tokens();
        let resolved = tokens_to_resolved(&tokens);
        let border_color = if self.speaking {
            resolved.get(ColorRole::Accent)
        } else {
            tokens.colors.border
        };
        let mut status_row = Element::row(4.0).align(Align::Center);
        if self.speaking {
            status_row = status_row.push(Badge::new("Speaking").tone(BadgeTone::Accent));
        }
        if self.muted {
            status_row = status_row.push(Badge::new("Muted").tone(BadgeTone::Danger));
        }
        Element::new(Role::Generic, format!("Video tile {}", self.name))
            .direction(Direction::Column)
            .align(Align::Center)
            .justify(Justify::SpaceBetween)
            .with_gap(4.0)
            .width(width)
            .padding(8.0)
            .radii([10.0; 4])
            .fill_role(ColorRole::Elevated)
            .border(Stroke {
                width: if self.speaking { 2.0 } else { 1.0 },
                color: border_color,
            })
            .push(Avatar::new(&self.name).size(32.0))
            .push(
                Element::column(2.0)
                    .align(Align::Center)
                    .push(Text::new(&self.name).color_role(ColorRole::Text))
                    .push(Text::caption(&self.role_label).color_role(ColorRole::TextMuted)),
            )
            .push(status_row)
    }
}

/// Adaptive `1×1` / `2×2` RTC participant grid.
#[derive(Clone, Debug)]
pub struct ParticipantGrid {
    /// Participants displayed in the grid.
    pub tiles: Vec<VideoTile>,
    /// Available container width (dp).
    pub width: f32,
}

impl ParticipantGrid {
    /// Create a new adaptive participant grid.
    #[must_use]
    pub fn new(tiles: Vec<VideoTile>, width: f32) -> Self {
        Self {
            tiles,
            width: width.max(200.0),
        }
    }

    /// Render the adaptive grid as 1 or 2 columns.
    #[must_use]
    pub fn to_element(&self) -> Element {
        let cols = if self.tiles.len() <= 1 || self.width < 340.0 {
            1
        } else {
            2
        };
        let gap = 8.0_f32;
        let tile_w = ((self.width - gap * (cols - 1) as f32) / cols as f32).max(120.0);
        let mut root = Element::new(Role::Generic, "Participant Grid")
            .direction(Direction::Column)
            .with_gap(gap);
        for chunk in self.tiles.chunks(cols) {
            let mut row = Element::row(gap).align(Align::Stretch);
            for tile in chunk {
                row = row.push(tile.to_element(tile_w));
            }
            root = root.push(row);
        }
        root
    }
}

impl From<ParticipantGrid> for View {
    fn from(value: ParticipantGrid) -> Self {
        View::Element(value.to_element())
    }
}

/// RTC call control bar (Mic / Cam / Share / Raise / Hangup with EI-07 `.destructive()`).
#[derive(Clone, Debug)]
pub struct CallControlBar {
    /// Microphone muted flag.
    pub mic_muted: bool,
    /// Camera active flag.
    pub cam_on: bool,
    /// Screen sharing flag.
    pub sharing: bool,
    /// Hand raised flag.
    pub hand_raised: bool,
    /// Action prefix (`"{prefix}:mic"`, `":cam"`, `":share"`, `":raise"`, `":hangup"`).
    pub action_prefix: String,
}

impl CallControlBar {
    /// Create a call control bar.
    #[must_use]
    pub fn new(
        mic_muted: bool,
        cam_on: bool,
        sharing: bool,
        hand_raised: bool,
        prefix: impl Into<String>,
    ) -> Self {
        Self {
            mic_muted,
            cam_on,
            sharing,
            hand_raised,
            action_prefix: prefix.into(),
        }
    }

    /// Render the control bar with EI-07 destructive protection on Hangup.
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let pill = |label: &str, name: &str, act: String, role: ColorRole, fg: ColorRole| {
            Element::new(Role::Button, name)
                .height(34.0)
                .padding_xy(12.0, 6.0)
                .align(Align::Center)
                .justify(Justify::Center)
                .radii([999.0; 4])
                .fill_role(role)
                .border(Stroke {
                    width: 1.0,
                    color: tokens.colors.border,
                })
                .action(act)
                .push(Text::caption(label).color_role(fg))
        };

        let hangup = pill(
            "Hangup",
            "End call",
            format!("{}:hangup", self.action_prefix),
            ColorRole::Danger,
            ColorRole::OnAccent,
        )
        .destructive();

        Element::row(6.0)
            .align(Align::Center)
            .flex_wrap(true)
            .push(pill(
                if self.mic_muted { "Mic Off" } else { "Mic On" },
                "Toggle microphone",
                format!("{}:mic", self.action_prefix),
                if self.mic_muted {
                    ColorRole::Warning
                } else {
                    ColorRole::Elevated
                },
                if self.mic_muted {
                    ColorRole::OnAccent
                } else {
                    ColorRole::Text
                },
            ))
            .push(pill(
                if self.cam_on { "Cam On" } else { "Cam Off" },
                "Toggle camera",
                format!("{}:cam", self.action_prefix),
                if self.cam_on {
                    ColorRole::Elevated
                } else {
                    ColorRole::Warning
                },
                if self.cam_on {
                    ColorRole::Text
                } else {
                    ColorRole::OnAccent
                },
            ))
            .push(pill(
                if self.sharing { "Sharing" } else { "Share" },
                "Toggle screen share",
                format!("{}:share", self.action_prefix),
                if self.sharing {
                    ColorRole::Accent
                } else {
                    ColorRole::Elevated
                },
                if self.sharing {
                    ColorRole::OnAccent
                } else {
                    ColorRole::Text
                },
            ))
            .push(pill(
                if self.hand_raised { "Lower" } else { "Raise" },
                "Raise or lower hand",
                format!("{}:raise", self.action_prefix),
                if self.hand_raised {
                    ColorRole::Info
                } else {
                    ColorRole::Elevated
                },
                if self.hand_raised {
                    ColorRole::OnAccent
                } else {
                    ColorRole::Text
                },
            ))
            .push(hangup)
    }
}

impl From<CallControlBar> for View {
    fn from(value: CallControlBar) -> Self {
        View::Element(value.to_element())
    }
}

/// High-contrast caption / subtitle overlay bar (EI-02 legible contrast).
#[derive(Clone, Debug)]
pub struct SubtitleOverlay {
    /// Active speaker name.
    pub speaker: String,
    /// Caption line text.
    pub caption: String,
}

impl SubtitleOverlay {
    /// Create a high-contrast subtitle overlay bar.
    #[must_use]
    pub fn new(speaker: impl Into<String>, caption: impl Into<String>) -> Self {
        Self {
            speaker: speaker.into(),
            caption: caption.into(),
        }
    }

    /// Render the subtitle bar as a `Role::Status` container.
    #[must_use]
    pub fn to_element(&self) -> Element {
        let resolved = tokens_to_resolved(&DefaultPack.tokens());
        Element::new(
            Role::Status,
            format!("Subtitle {}: {}", self.speaker, self.caption),
        )
        .direction(Direction::Row)
        .align(Align::Center)
        .justify(Justify::Center)
        .with_gap(8.0)
        .padding_xy(14.0, 6.0)
        .radii([8.0; 4])
        .fill_role(ColorRole::Elevated)
        .border(Stroke {
            width: 1.5,
            color: resolved.get(ColorRole::Accent),
        })
        .push(Text::caption(format!("[{}]", self.speaker)).color_role(ColorRole::Text))
        .push(Text::caption(&self.caption).color_role(ColorRole::Text))
    }
}

impl From<SubtitleOverlay> for View {
    fn from(value: SubtitleOverlay) -> Self {
        View::Element(value.to_element())
    }
}
