//! Foundation Task 4：校验根工作区包含旧 Tauri 入口、原生 GPUI 入口与独立 mOCR sidecar，
//! 且 `ipaste-gpui` 锁定 `gpui = 0.2.2`、正常依赖不含 Tauri/Wry/WebView/ORT/blade-graphics。

use std::process::Command;

#[test]
fn workspace_has_legacy_native_and_separate_ocr_bins() {
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace_root = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .expect("apps/ipaste-gpui 应位于仓库根两层目录之下");

    let output = Command::new(env!("CARGO"))
        .args(["metadata", "--locked", "--format-version", "1"])
        .current_dir(workspace_root)
        .output()
        .expect("执行 cargo metadata 失败");
    assert!(
        output.status.success(),
        "cargo metadata --locked 失败：{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let meta: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("解析 cargo metadata JSON 失败");

    let members: Vec<&str> = meta["workspace_members"]
        .as_array()
        .expect("缺少 workspace_members")
        .iter()
        .filter_map(|v| v.as_str())
        .collect();

    let packages = meta["packages"].as_array().expect("缺少 packages");

    let ipaste_pkg = packages
        .iter()
        .find(|p| p["name"] == "ipaste")
        .expect("找不到包 ipaste");
    assert!(
        members
            .iter()
            .any(|m| Some(*m) == ipaste_pkg["id"].as_str()),
        "根工作区应包含旧包 ipaste：{members:?}"
    );
    let ipaste_bins: Vec<&str> = ipaste_pkg["targets"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| {
            t["kind"]
                .as_array()
                .is_some_and(|kinds| kinds.iter().any(|k| k == "bin"))
        })
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(
        ipaste_bins.contains(&"ipaste"),
        "ipaste 主程序二进制缺失：{ipaste_bins:?}"
    );
    assert!(
        ipaste_bins.contains(&"mocr_engine"),
        "mocr_engine 独立 sidecar 二进制缺失：{ipaste_bins:?}"
    );

    let gpui_pkg = packages
        .iter()
        .find(|p| p["name"] == "ipaste-gpui")
        .expect("找不到包 ipaste-gpui");
    assert!(
        members.iter().any(|m| Some(*m) == gpui_pkg["id"].as_str()),
        "根工作区应包含新包 ipaste-gpui：{members:?}"
    );
    let gpui_dep = gpui_pkg["dependencies"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["name"] == "gpui" && d["kind"].is_null())
        .expect("ipaste-gpui 应声明正常依赖 gpui");
    assert_eq!(
        gpui_dep["req"].as_str(),
        Some("=0.2.2"),
        "ipaste-gpui 必须锁定经过 Phase 0 验证的 gpui =0.2.2"
    );

    // 验证 ipaste-gpui 的正常依赖树不包含 Tauri/Wry/WebView/ORT/blade-graphics
    let tree_out = Command::new(env!("CARGO"))
        .args(["tree", "--locked", "-p", "ipaste-gpui", "-e", "normal"])
        .current_dir(workspace_root)
        .output()
        .expect("执行 cargo tree 失败");
    assert!(
        tree_out.status.success(),
        "cargo tree 失败：{}",
        String::from_utf8_lossy(&tree_out.stderr)
    );
    let tree = String::from_utf8_lossy(&tree_out.stdout);
    for forbidden in [
        "tauri ",
        "wry ",
        "webview2-com ",
        "ort ",
        "ort-sys ",
        "blade-graphics ",
    ] {
        assert!(
            !tree.contains(forbidden),
            "ipaste-gpui 正常依赖树不得包含 `{}`",
            forbidden.trim()
        );
    }
}
