//! HarmonyOS `onContinue` 分布式接续 `FHMC` 有界编解码器(`SPEC-V3-03-R4`)。
//!
//! 线格式(小端,含 FNV-1a 64-bit 校验):
//! - `[0..4]`: 魔数 `b"FHMC"`
//! - `[4..6]`: 版本 `u16` (当前固定 `1`)
//! - `[6..8]`: `route` UTF-8 字节长度 `u16`
//! - `[8..12]`: `state_json` UTF-8 字节长度 `u32`
//! - `[12..12 + route_len]`: 路由字符串(须命中白名单)
//! - `[12 + route_len .. 12 + route_len + state_len]`: 状态 JSON 字节
//! - 尾部 8 字节: 上述全部字节的 FNV-1a 64-bit 校验和
//!
//! 总序列化长度严格上限 [`MAX_CONTINUITY_BYTES`] (`128 KiB`)。

use forma_kernel::FormaError;

/// `FHMC` 分布式接续包魔数。
pub const CONTINUITY_MAGIC: [u8; 4] = *b"FHMC";
/// 当前支持的接续协议版本。
pub const CONTINUITY_VERSION: u16 = 1;
/// 接续信封序列化总字节上限(`128 KiB`)。
pub const MAX_CONTINUITY_BYTES: usize = 128 * 1024;
/// 头部字节数(magic 4 + version 2 + route_len 2 + state_len 4)。
const HEADER_LEN: usize = 12;
/// 校验尾字节数(FNV-1a 64-bit)。
const CHECKSUM_LEN: usize = 8;

/// 分布式接续序列化信封(魔数 `b"FHMC"`,版本 1,上限 `128 KiB`)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContinuityEnvelope {
    /// 协议版本号(必须为 [`CONTINUITY_VERSION`])。
    pub version: u16,
    /// 目标应用路由(恢复与编码时均须命中显式白名单)。
    pub route: String,
    /// 序列化状态 JSON UTF-8 字节。
    pub state_json: Vec<u8>,
}

impl ContinuityEnvelope {
    /// 构造默认版本(`1`)接续信封。
    #[must_use]
    pub fn new(route: impl Into<String>, state_json: Vec<u8>) -> Self {
        Self {
            version: CONTINUITY_VERSION,
            route: route.into(),
            state_json,
        }
    }

    /// 校验并编码为有界 `FHMC` 字节包。
    ///
    /// # Errors
    /// 版本非法、路由不在白名单、状态非有效 UTF-8 或总长度超过 `128 KiB` 时返回
    /// [`FormaError::InvalidOperation`]。
    pub fn encode(&self, allowed_routes: &[&str]) -> Result<Vec<u8>, FormaError> {
        if self.version != CONTINUITY_VERSION {
            return Err(invalid_continuity(format!(
                "不支持的 FHMC 版本: {}",
                self.version
            )));
        }
        validate_route(&self.route, allowed_routes)?;
        validate_state_json(&self.state_json)?;

        let route_bytes = self.route.as_bytes();
        let route_len = u16::try_from(route_bytes.len())
            .map_err(|_| invalid_continuity("FHMC route 长度超出 u16 上限"))?;
        let state_len = u32::try_from(self.state_json.len())
            .map_err(|_| invalid_continuity("FHMC state_json 长度超出 u32 上限"))?;
        let total = HEADER_LEN
            .saturating_add(route_bytes.len())
            .saturating_add(self.state_json.len())
            .saturating_add(CHECKSUM_LEN);
        if total > MAX_CONTINUITY_BYTES {
            return Err(invalid_continuity(format!(
                "FHMC 载荷({total}B)超过上限 {MAX_CONTINUITY_BYTES}B"
            )));
        }

        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(&CONTINUITY_MAGIC);
        out.extend_from_slice(&self.version.to_le_bytes());
        out.extend_from_slice(&route_len.to_le_bytes());
        out.extend_from_slice(&state_len.to_le_bytes());
        out.extend_from_slice(route_bytes);
        out.extend_from_slice(&self.state_json);
        let checksum = fnv1a_64(&out);
        out.extend_from_slice(&checksum.to_le_bytes());
        Ok(out)
    }

    /// 校验魔数、版本、校验和、总长上限与路由白名单并解码 `FHMC` 字节包。
    ///
    /// # Errors
    /// 任意校验失败均返回 [`FormaError::InvalidOperation`],在修改应用状态前整包拒绝。
    pub fn decode(bytes: &[u8], allowed_routes: &[&str]) -> Result<Self, FormaError> {
        if bytes.len() > MAX_CONTINUITY_BYTES {
            return Err(invalid_continuity(format!(
                "FHMC 载荷({}B)超过上限 {MAX_CONTINUITY_BYTES}B",
                bytes.len()
            )));
        }
        if bytes.len() < HEADER_LEN + CHECKSUM_LEN {
            return Err(invalid_continuity("FHMC 载荷截断,不足头部与校验尾长度"));
        }
        if bytes[..4] != CONTINUITY_MAGIC {
            return Err(invalid_continuity("FHMC 魔数校验失败"));
        }
        let version = u16::from_le_bytes([bytes[4], bytes[5]]);
        if version != CONTINUITY_VERSION {
            return Err(invalid_continuity(format!("未知的 FHMC 版本: {version}")));
        }

        let body_end = bytes.len() - CHECKSUM_LEN;
        let expected_sum = u64::from_le_bytes([
            bytes[body_end],
            bytes[body_end + 1],
            bytes[body_end + 2],
            bytes[body_end + 3],
            bytes[body_end + 4],
            bytes[body_end + 5],
            bytes[body_end + 6],
            bytes[body_end + 7],
        ]);
        let actual_sum = fnv1a_64(&bytes[..body_end]);
        if actual_sum != expected_sum {
            return Err(invalid_continuity("FHMC 校验和不匹配"));
        }

        let route_len = usize::from(u16::from_le_bytes([bytes[6], bytes[7]]));
        let state_len = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
        let expected_len = HEADER_LEN
            .saturating_add(route_len)
            .saturating_add(state_len)
            .saturating_add(CHECKSUM_LEN);
        if expected_len != bytes.len() {
            return Err(invalid_continuity("FHMC 载荷长度与头部字段不一致"));
        }

        let route_start = HEADER_LEN;
        let route_end = route_start + route_len;
        let route = std::str::from_utf8(&bytes[route_start..route_end])
            .map_err(|_| invalid_continuity("FHMC route 非合法 UTF-8"))?
            .to_owned();
        validate_route(&route, allowed_routes)?;

        let state_json = bytes[route_end..route_end + state_len].to_vec();
        validate_state_json(&state_json)?;

        Ok(Self {
            version,
            route,
            state_json,
        })
    }
}

fn validate_route(route: &str, allowed_routes: &[&str]) -> Result<(), FormaError> {
    if route.is_empty() || route.chars().any(char::is_control) {
        return Err(invalid_continuity("FHMC route 为空或含控制字符"));
    }
    if !allowed_routes.contains(&route) {
        return Err(invalid_continuity(format!(
            "FHMC route '{route}' 未命中白名单"
        )));
    }
    Ok(())
}

/// 仅校验 UTF-8 与外层 JSON 定界符(`{...}` 或 `[...]`);完整语法校验由上层反序列化器承担
/// (`forma-platform` 保持零 `serde_json` 依赖)。
fn validate_state_json(state_json: &[u8]) -> Result<(), FormaError> {
    let text = std::str::from_utf8(state_json)
        .map_err(|_| invalid_continuity("FHMC state_json 非合法 UTF-8"))?;
    let trimmed = text.trim();
    if !(trimmed.starts_with('{') && trimmed.ends_with('}')
        || trimmed.starts_with('[') && trimmed.ends_with(']'))
    {
        return Err(invalid_continuity("FHMC state_json 必须是 JSON 对象或数组"));
    }
    Ok(())
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

fn invalid_continuity(reason: impl Into<String>) -> FormaError {
    FormaError::InvalidOperation {
        reason: reason.into(),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn fhmc_roundtrip_and_rejects_bad_magic_version_oversize_and_route() {
        let allowed = ["/home", "/editor", "/settings"];
        let env = ContinuityEnvelope::new("/editor", br#"{"docId":"abc","cursor":42}"#.to_vec());
        let wire = env.encode(&allowed).unwrap();
        assert!(wire.len() <= MAX_CONTINUITY_BYTES);
        let decoded = ContinuityEnvelope::decode(&wire, &allowed).unwrap();
        assert_eq!(decoded, env);

        // Bad magic must fail.
        let mut bad_magic = wire.clone();
        bad_magic[0] = b'X';
        assert!(ContinuityEnvelope::decode(&bad_magic, &allowed).is_err());

        // Unknown version must fail (even with recomputed checksum).
        let mut bad_version = wire.clone();
        bad_version[4] = 2;
        bad_version[5] = 0;
        let body_end = bad_version.len() - CHECKSUM_LEN;
        let sum = fnv1a_64(&bad_version[..body_end]).to_le_bytes();
        bad_version[body_end..].copy_from_slice(&sum);
        assert!(ContinuityEnvelope::decode(&bad_version, &allowed).is_err());

        // Tampered payload byte must fail checksum verification.
        let mut tampered = wire.clone();
        tampered[HEADER_LEN + 2] ^= 0x01;
        assert!(ContinuityEnvelope::decode(&tampered, &allowed).is_err());

        // Disallowed route must fail both encode and decode.
        let evil = ContinuityEnvelope::new("/admin/../shell", br#"{}"#.to_vec());
        assert!(evil.encode(&allowed).is_err());
        assert!(ContinuityEnvelope::decode(&wire, &["/home"]).is_err());

        // Oversized payload (128 KiB + 1) must be rejected on both encode and decode.
        let mut huge_json = Vec::with_capacity(MAX_CONTINUITY_BYTES);
        huge_json.extend_from_slice(br#"{"pad":""#);
        huge_json.resize(MAX_CONTINUITY_BYTES - 2, b'a');
        huge_json.extend_from_slice(br#""}"#);
        let huge = ContinuityEnvelope::new("/home", huge_json);
        assert!(huge.encode(&allowed).is_err());

        let oversize_wire = vec![0u8; MAX_CONTINUITY_BYTES + 1];
        assert!(ContinuityEnvelope::decode(&oversize_wire, &allowed).is_err());
    }
}
