//! 测试支撑:独占创建的临时目录(仅在 `cfg(test)` 下编译)。
//!
//! 为什么不用「纳秒时间戳 + `create_dir_all`」:`SystemTime::now()` 在 macOS 上的
//! 分辨率是 1 微秒,并行测试同时起步会拿到同一个值,两个测试于是共用同一个仓库,
//! 两次 `git init` 竞争后随机失败(提交前门禁偶发红)。这里以时间戳 + 进程号 +
//! 进程内序号命名,并用独占创建兜底:目录已存在就换名重试。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static SEQ: AtomicU64 = AtomicU64::new(0);

/// 独占创建一个唯一的临时目录;已存在则换名重试。
pub(crate) fn unique_temp_dir(prefix: &str) -> PathBuf {
    loop {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("{prefix}-{}-{nanos}-{seq}", std::process::id()));
        match std::fs::create_dir(&root) {
            Ok(()) => return root,
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => panic!("create {}: {err}", root.display()),
        }
    }
}
