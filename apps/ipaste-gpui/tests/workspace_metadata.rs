//! 工作区只保留原生桌面入口。推理程序独立构建，桌面依赖树不链接 ONNX Runtime。

use std::process::Command;

#[test]
fn workspace_has_native_desktop_and_separate_ocr_bins() {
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

    for package in packages {
        let name = package["name"].as_str().expect("缺少包名");
        assert!(
            !matches!(
                name,
                "ipaste" | "tauri" | "tauri-build" | "wry" | "webview2-com" | "ts-rs"
            ),
            "工作区不应重新引入已退役的包 {name}"
        );
    }
    for icon in [
        "icon.ico",
        "icon.icns",
        "tray-icon.png",
        "tray-icon-windows.png",
    ] {
        assert!(
            workspace_root.join("assets/icons").join(icon).is_file(),
            "缺少图标 {icon}"
        );
    }

    let sidecar = packages
        .iter()
        .find(|p| p["name"] == "mocr-engine")
        .expect("找不到独立推理包 mocr-engine");
    assert!(members.iter().any(|m| Some(*m) == sidecar["id"].as_str()));
    let engine_bin = sidecar["targets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "mocr_engine" && t["kind"] == serde_json::json!(["bin"]))
        .expect("缺少 mocr_engine 二进制");
    assert_eq!(engine_bin["required-features"], serde_json::json!(["onnx"]));
    assert!(sidecar["features"]["onnx"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == "dep:ort"));
    assert!(sidecar["dependencies"]
        .as_array()
        .unwrap()
        .iter()
        .any(|d| d["name"] == "ort" && d["optional"] == true));

    let gpui_pkg = packages
        .iter()
        .find(|p| p["name"] == "ipaste-gpui")
        .expect("找不到包 ipaste-gpui");
    assert!(
        members.iter().any(|m| Some(*m) == gpui_pkg["id"].as_str()),
        "根工作区应包含新包 ipaste-gpui：{members:?}"
    );
    assert!(gpui_pkg["targets"]
        .as_array()
        .unwrap()
        .iter()
        .any(|target| {
            target["name"] == "ipaste-gpui" && target["kind"] == serde_json::json!(["bin"])
        }));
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
