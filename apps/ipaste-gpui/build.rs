//! 编译期辅助：在 Windows Release/Debug 构建中，若环境存在 `rc.exe` 则把应用图标嵌入 PE 资源，
//! 确保任务栏、窗口标题栏与资源管理器直接显示正版 iPaste 图标；缺失工具时优雅降级不阻断构建。

fn main() {
    println!("cargo:rerun-if-changed=../../src-tauri/icons/icon.ico");
    println!("cargo:rerun-if-env-changed=IPASTE_UPDATER_R2_ENDPOINT");

    #[cfg(target_os = "windows")]
    embed_windows_icon();
}

#[cfg(target_os = "windows")]
fn embed_windows_icon() {
    use std::path::PathBuf;
    use std::process::Command;

    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    let icon_path = manifest_dir
        .join("..")
        .join("..")
        .join("src-tauri")
        .join("icons")
        .join("icon.ico");
    if !icon_path.is_file() {
        return;
    }

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap_or_default());
    let rc_path = out_dir.join("ipaste_icon.rc");
    let res_path = out_dir.join("ipaste_icon.res");

    let escaped = icon_path.to_string_lossy().replace('\\', "\\\\");
    let rc_content = format!("1 ICON \"{escaped}\"\r\n");
    if std::fs::write(&rc_path, rc_content).is_err() {
        return;
    }

    if let Some(rc_bin) = find_rc_exe() {
        let ok = Command::new(rc_bin)
            .args(["/nologo", "/fo"])
            .arg(&res_path)
            .arg(&rc_path)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok && res_path.is_file() {
            println!(
                "cargo:rustc-link-arg-bin=ipaste-gpui={}",
                res_path.display()
            );
        }
    }
}

#[cfg(target_os = "windows")]
fn find_rc_exe() -> Option<std::path::PathBuf> {
    use std::path::PathBuf;
    use std::process::Command;

    if Command::new("rc.exe")
        .arg("/?")
        .output()
        .map(|o| o.status.success() || !o.stdout.is_empty() || !o.stderr.is_empty())
        .unwrap_or(false)
    {
        return Some(PathBuf::from("rc.exe"));
    }

    let kits_root = PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let entries = std::fs::read_dir(kits_root).ok()?;
    let mut versions: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    versions.sort();
    for dir in versions.into_iter().rev() {
        let candidate = dir.join("x64").join("rc.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}
