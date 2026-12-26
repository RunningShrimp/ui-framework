//! android 目标构建脚本(M7.6/M7.8):链入 NDK `android_native_app_glue` 静态库
//! 并声明 `libandroid`/`liblog`;入口导出契约见下方注释与 `src/host.rs`。

use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    if let Err(error) = run() {
        eprintln!("forma-android-e2e build.rs 失败: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let target = env::var("TARGET").map_err(|_| "TARGET 未设置".to_owned())?;
    if target != "aarch64-linux-android" {
        return Ok(());
    }
    let ndk = PathBuf::from(
        env::var("ANDROID_NDK_HOME")
            .map_err(|_| "ANDROID_NDK_HOME 未设置(需要 NDK r27+)".to_owned())?,
    );
    let host_tag = if cfg!(target_os = "macos") {
        "darwin-x86_64"
    } else if cfg!(target_os = "windows") {
        "windows-x86_64"
    } else {
        "linux-x86_64"
    };
    let bin = ndk
        .join("toolchains")
        .join("llvm")
        .join("prebuilt")
        .join(host_tag)
        .join("bin");
    let clang = bin.join("aarch64-linux-android24-clang");
    let ar = bin.join("llvm-ar");
    let glue_source = ndk
        .join("sources")
        .join("android")
        .join("native_app_glue")
        .join("android_native_app_glue.c");
    let out_dir = PathBuf::from(env::var("OUT_DIR").map_err(|_| "OUT_DIR 未设置".to_owned())?);
    let glue_object = out_dir.join("android_native_app_glue.o");
    // glue 以静态库形式链接。**入口导出契约**:rustc 对 cdylib 施加 version
    // script(只导出 Rust `#[no_mangle]` 符号),C 侧定义的
    // ANativeActivity_onCreate 会被降为 local 导致 NativeActivity 找不到入口
    // (E4 实测 UnsatisfiedLinkError 根因,-u/--export-dynamic-symbol 均无法
    // 对抗 version script)。故编译期 -D 把 glue 入口重命名为
    // forma_glue_activity_on_create,由 host.rs 的 Rust 包装转发并导出。
    let glue_archive = out_dir.join("libandroid_native_app_glue.a");
    let compile = Command::new(&clang)
        .arg("-c")
        .arg(&glue_source)
        .arg("-DANativeActivity_onCreate=forma_glue_activity_on_create")
        .arg("-o")
        .arg(&glue_object)
        .status()
        .map_err(|error| format!("启动 clang 失败({}): {error}", clang.display()))?;
    if !compile.success() {
        return Err(format!("编译 native_app_glue 失败: {}", clang.display()));
    }
    let archive = Command::new(&ar)
        .arg("rcs")
        .arg(&glue_archive)
        .arg(&glue_object)
        .status()
        .map_err(|error| format!("启动 llvm-ar 失败({}): {error}", ar.display()))?;
    if !archive.success() {
        return Err(format!("打包 native_app_glue 失败: {}", ar.display()));
    }
    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=android_native_app_glue");
    // 归档成员由 host.rs 包装对 forma_glue_activity_on_create 的引用按需拉取,
    // 无需 -u 强制符号。
    println!("cargo:rustc-link-lib=dylib=android");
    println!("cargo:rustc-link-lib=dylib=log");
    // FORMA-AND-001：NDK r27 默认的 4 KiB 段对齐无法满足 16 KiB 页要求。
    println!("cargo:rustc-link-arg-cdylib=-Wl,-z,max-page-size=16384");
    println!("cargo:rerun-if-env-changed=ANDROID_NDK_HOME");
    println!("cargo:rerun-if-changed={}", glue_source.display());
    Ok(())
}
