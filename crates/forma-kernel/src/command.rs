//! 命令标识与快捷键组合(Wave 11A L0 `Copy` 值句柄,SPEC-V2-01 §3.3.1)。
//!
//! 命令注册表与 HITL 闸门位于上层 `forma-runtime::command`;本模块仅保留纯 `core`
//! 的稳定标识 [`CommandId`] 与平台无关快捷键组合 [`KeyChord`]。

use crate::events::Key;

/// FNV-1a 64-bit 偏移基数。
const FNV1A_64_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
/// FNV-1a 64-bit 质数。
const FNV1A_64_PRIME: u64 = 0x0100_0000_01b3;

/// 稳定命令标识(由命令名经 FNV-1a 64-bit 确定性派生,`Copy` 值句柄)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct CommandId(pub u64);

impl CommandId {
    /// 通过 FNV-1a 64-bit 哈希由命令名构造确定性 [`CommandId`]。
    #[must_use]
    pub const fn from_name(name: &str) -> Self {
        let bytes = name.as_bytes();
        let mut hash = FNV1A_64_OFFSET_BASIS;
        let mut i = 0;
        while i < bytes.len() {
            hash ^= bytes[i] as u64;
            hash = hash.wrapping_mul(FNV1A_64_PRIME);
            i += 1;
        }
        Self(hash)
    }

    /// 返回底层原始 `u64` 哈希值。
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }
}

/// 平台无关快捷键组合(`primary` 对应 macOS Cmd / 其他平台 Ctrl)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub struct KeyChord {
    /// 主修饰键(macOS Cmd / Windows・Linux Ctrl)。
    pub primary: bool,
    /// Shift 修饰键。
    pub shift: bool,
    /// Alt/Option 修饰键。
    pub alt: bool,
    /// 目标键位。
    pub key: Key,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_id_from_name_is_deterministic_fnv1a() {
        let a1 = CommandId::from_name("file.save");
        let a2 = CommandId::from_name("file.save");
        let b = CommandId::from_name("file.open");
        assert_eq!(a1, a2);
        assert_eq!(a1.raw(), a2.raw());
        assert_ne!(a1, b);
        assert_eq!(CommandId::from_name("").raw(), 0xcbf2_9ce4_8422_2325);
    }

    #[test]
    fn key_chord_is_copy_and_preserves_modifiers() {
        let chord = KeyChord {
            primary: true,
            shift: false,
            alt: true,
            key: Key::Enter,
        };
        let copied = chord;
        assert_eq!(chord, copied);
        assert!(copied.primary && !copied.shift && copied.alt);
    }
}
