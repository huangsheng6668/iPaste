//! User-controlled login item, shared name with the previous desktop app.
//! The OS is authoritative. Merely reading settings never registers the app.
use ipaste_core::error::AppError;

#[cfg(any(windows, target_os = "macos"))]
fn launcher(exe: &std::path::Path) -> Result<auto_launch::AutoLaunch, AppError> {
    let path = exe
        .to_str()
        .ok_or_else(|| AppError::path_resolution("应用路径不是有效 Unicode"))?;
    // auto-launch 0.5 joins Windows arguments with spaces without quoting the path.
    #[cfg(windows)]
    let path = &format!(r#""{path}""#);
    auto_launch::AutoLaunchBuilder::new()
        .set_app_name("iPaste")
        .set_app_path(path)
        .set_use_launch_agent(true)
        .set_args(&["--background"])
        .build()
        .map_err(|e| AppError::internal(e.to_string()))
}

#[cfg(any(windows, target_os = "macos"))]
pub fn login_item(requested: Option<bool>) -> Result<bool, AppError> {
    let exe = std::env::current_exe().map_err(|e| AppError::path_resolution(e.to_string()))?;
    let app = launcher(&exe)?;
    let read = || {
        app.is_enabled()
            .map_err(|e| AppError::internal(e.to_string()))
    };
    let Some(enabled) = requested else {
        return read();
    };
    if enabled {
        app.enable()
            .map_err(|e| AppError::internal(e.to_string()))?;
    } else {
        app.disable()
            .map_err(|e| AppError::internal(e.to_string()))?;
    }
    let actual = read()?;
    if actual != enabled {
        return Err(AppError::internal("登录启动状态未生效"));
    }
    Ok(actual)
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn login_item(_: Option<bool>) -> Result<bool, AppError> {
    Err(AppError::internal("当前平台不支持登录启动"))
}

#[cfg(all(test, windows))]
#[test]
fn windows_login_command_quotes_paths_and_has_no_preview_arguments() {
    let app = launcher(std::path::Path::new(r"C:\Program Files\iPaste\iPaste.exe")).unwrap();
    assert_eq!(app.get_app_name(), "iPaste");
    assert_eq!(
        app.get_app_path(),
        r#""C:\Program Files\iPaste\iPaste.exe""#
    );
    assert_eq!(app.get_args(), &["--background"]);
}
