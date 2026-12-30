//! Flattened UniFFI error enum mapped from [`forma_kernel::FormaError`] (`ADR-019`).

use std::fmt;

use forma_kernel::FormaError;

/// Unified error type exported across Swift, Kotlin, and Python (`ADR-019`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Error)]
pub enum FormaFfiError {
    /// Handle refers to a recycled, expired, or disposed node.
    StaleNode {
        /// Human-readable error detail.
        message: String,
    },
    /// Tree mutation would introduce a parent-child cycle.
    NodeCycle {
        /// Human-readable error detail.
        message: String,
    },
    /// Reactive dependency cycle or re-entrancy depth overflow.
    ReactiveCycleDetected {
        /// Cycle path slot indices.
        cycle: Vec<u32>,
    },
    /// Single-frame layout exceeded `MAX_LAYOUT_PASSES`.
    LayoutThrash {
        /// Number of passes executed before tripping the breaker.
        passes: u32,
    },
    /// Frame scheduler phase or re-entrancy guard violation.
    PhaseViolation {
        /// Human-readable error detail.
        message: String,
    },
    /// Child insertion index out of bounds.
    OutOfBounds {
        /// Requested insertion index.
        index: u32,
        /// Current child count of the parent.
        child_count: u32,
    },
    /// Interactive accessibility node is missing a non-empty accessible name.
    MissingAccessibleName {
        /// Node arena slot index.
        node_index: u32,
        /// Node arena slot generation.
        node_generation: u32,
    },
    /// Action rejected by HITL approval shield or synthetic input policy.
    PolicyBlocked {
        /// Human-readable error detail.
        message: String,
    },
    /// Extension call denied by capability sandbox.
    CapabilityDenied {
        /// Extension identifier.
        extension: String,
        /// Rejection reason.
        reason: String,
    },
    /// Caller supplied malformed JSON, FUIC bytes, key name, or style parameter.
    InvalidInput {
        /// Human-readable error detail.
        message: String,
    },
    /// Session Actor thread has stopped or its channel disconnected.
    SessionClosed,
    /// Unexpected internal error (lock poison, reactive compute failure, queue limit).
    Internal {
        /// Human-readable error detail.
        message: String,
    },
}

impl fmt::Display for FormaFfiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::StaleNode { message }
            | Self::NodeCycle { message }
            | Self::PhaseViolation { message }
            | Self::PolicyBlocked { message }
            | Self::InvalidInput { message }
            | Self::Internal { message } => write!(f, "{message}"),
            Self::ReactiveCycleDetected { cycle } => {
                write!(f, "reactive cycle detected: {cycle:?}")
            }
            Self::LayoutThrash { passes } => {
                write!(f, "layout thrash detected after {passes} passes")
            }
            Self::OutOfBounds { index, child_count } => {
                write!(
                    f,
                    "insert index {index} out of bounds (count {child_count})"
                )
            }
            Self::MissingAccessibleName {
                node_index,
                node_generation,
            } => write!(
                f,
                "interactive node ({node_index}:{node_generation}) missing accessible name"
            ),
            Self::CapabilityDenied { extension, reason } => {
                write!(f, "capability denied for {extension}: {reason}")
            }
            Self::SessionClosed => write!(f, "forma session is closed"),
        }
    }
}

impl std::error::Error for FormaFfiError {}

impl From<FormaError> for FormaFfiError {
    fn from(err: FormaError) -> Self {
        match err {
            FormaError::StaleNode | FormaError::Disposed => Self::StaleNode {
                message: err.to_string(),
            },
            FormaError::NodeCycle => Self::NodeCycle {
                message: err.to_string(),
            },
            FormaError::ReactiveCycleDetected { cycle } => Self::ReactiveCycleDetected { cycle },
            FormaError::LayoutThrash { passes } => Self::LayoutThrash { passes },
            FormaError::GuardViolation(_) | FormaError::PhaseSkipped { .. } => {
                Self::PhaseViolation {
                    message: err.to_string(),
                }
            }
            FormaError::InsertIndexOutOfBounds { index, child_count } => {
                Self::OutOfBounds { index, child_count }
            }
            FormaError::MissingAccessibleName { node } => Self::MissingAccessibleName {
                node_index: node.index,
                node_generation: node.generation,
            },
            FormaError::HitlApprovalRequired { .. } | FormaError::SyntheticInputBlocked { .. } => {
                Self::PolicyBlocked {
                    message: err.to_string(),
                }
            }
            FormaError::CapabilityDenied { extension, reason } => {
                Self::CapabilityDenied { extension, reason }
            }
            FormaError::InvalidOperation { reason } => Self::InvalidInput { message: reason },
            FormaError::ReactiveComputeFailed
            | FormaError::TransactionStale { .. }
            | FormaError::ListenerLimitReached { .. }
            | FormaError::ApprovalQueueFull { .. }
            | FormaError::Platform { .. } => Self::Internal {
                message: err.to_string(),
            },
        }
    }
}
