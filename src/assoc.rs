use std::path::PathBuf;

use anyhow::Result;

#[derive(Debug, Clone)]
pub struct AssocStatus {
    pub supported: bool,
    pub registered: bool,
    pub gui_path: Option<PathBuf>,
    pub cli_path: Option<PathBuf>,
    pub in_user_path: bool,
}

/// 推算同一安裝目錄下的 `xce-gui` 與 `xce` 執行檔位置。
pub fn locate_binaries() -> (Option<PathBuf>, Option<PathBuf>) {
    let exe_name = if cfg!(windows) { "xce.exe" } else { "xce" };
    let gui_name = if cfg!(windows) {
        "xce-gui.exe"
    } else {
        "xce-gui"
    };
    let Some(cur) = std::env::current_exe().ok() else {
        return (None, None);
    };
    let Some(dir) = cur.parent() else {
        return (None, None);
    };
    let cli = dir.join(exe_name);
    let gui = dir.join(gui_name);
    (
        cli.exists().then_some(cli),
        gui.exists().then_some(gui),
    )
}

#[cfg(target_os = "windows")]
mod win {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use anyhow::{bail, Context, Result};

    use super::{locate_binaries, AssocStatus};

    fn reg_add(key: &str, value_name: Option<&str>, data: &str) -> Result<()> {
        let mut cmd = Command::new("reg");
        cmd.args(["add", key, "/f"]);
        match value_name {
            Some(name) => {
                cmd.args(["/v", name]);
            }
            None => {
                cmd.arg("/ve");
            }
        }
        cmd.args(["/t", "REG_SZ", "/d", data]);
        let status = cmd
            .status()
            .with_context(|| format!("執行 reg add 失敗: {key}"))?;
        if !status.success() {
            bail!("無法寫入使用者登錄檔: {key}");
        }
        Ok(())
    }

    fn reg_delete_tree(key: &str) {
        let _ = Command::new("reg")
            .args(["delete", key, "/f"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }

    fn reg_query_exists(key: &str) -> bool {
        Command::new("reg")
            .args(["query", key])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }

    fn bin_dir(cli: &Option<PathBuf>, gui: &Option<PathBuf>) -> Option<PathBuf> {
        cli.as_ref()
            .or(gui.as_ref())
            .and_then(|p| p.parent())
            .map(|p| p.to_path_buf())
    }

    fn check_in_user_path(dir: &Path) -> bool {
        let out = Command::new("reg")
            .args(["query", r"HKCU\Environment", "/v", "Path"])
            .output();
        let Ok(out) = out else {
            return false;
        };
        if !out.status.success() {
            return false;
        }
        let text = String::from_utf8_lossy(&out.stdout).to_ascii_lowercase();
        let target = dir
            .to_string_lossy()
            .trim_end_matches('\\')
            .to_ascii_lowercase();
        text.contains(&target)
    }

    fn notify_shell_change() {
        let _ = Command::new("ie4uinit.exe")
            .arg("-show")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }

    pub fn status() -> AssocStatus {
        let (cli, gui) = locate_binaries();
        let registered = reg_query_exists(r"HKCU\Software\Classes\XCE.Archive\shell\open\command");
        let in_user_path = bin_dir(&cli, &gui)
            .map(|d| check_in_user_path(&d))
            .unwrap_or(false);
        AssocStatus {
            supported: true,
            registered,
            gui_path: gui,
            cli_path: cli,
            in_user_path,
        }
    }

    pub fn install(include_context_menu: bool, add_to_path: bool) -> Result<String> {
        let (cli, gui) = locate_binaries();
        let target_gui = gui
            .clone()
            .or_else(|| cli.clone())
            .context("找不到 xce-gui.exe 或 xce.exe，請確認執行檔位於同一資料夾")?;
        let gui_s = target_gui.to_string_lossy();

        // 1. 註冊 .xce 副檔名與雙擊開啟（免系統管理員，僅寫入 HKCU\Software\Classes）
        reg_add(r"HKCU\Software\Classes\.xce", None, "XCE.Archive")?;
        reg_add(
            r"HKCU\Software\Classes\.xce\OpenWithProgids",
            Some("XCE.Archive"),
            "",
        )?;
        reg_add(r"HKCU\Software\Classes\XCE.Archive", None, "XCE Archive")?;
        reg_add(
            r"HKCU\Software\Classes\XCE.Archive\DefaultIcon",
            None,
            &format!("\"{gui_s}\",0"),
        )?;
        reg_add(
            r"HKCU\Software\Classes\XCE.Archive\shell\open",
            None,
            "Open with XCE",
        )?;
        reg_add(
            r"HKCU\Software\Classes\XCE.Archive\shell\open\command",
            None,
            &format!("\"{gui_s}\" \"%1\""),
        )?;
        reg_add(
            r"HKCU\Software\Classes\XCE.Archive\shell\extract",
            None,
            "Extract with XCE",
        )?;
        reg_add(
            r"HKCU\Software\Classes\XCE.Archive\shell\extract\command",
            None,
            &format!("\"{gui_s}\" --unpack \"%1\""),
        )?;

        // 2. 選擇性加入任意檔案／資料夾右鍵選單「Compress with XCE」
        if include_context_menu {
            reg_add(
                r"HKCU\Software\Classes\*\shell\XCE.Compress",
                None,
                "Compress with XCE",
            )?;
            reg_add(
                r"HKCU\Software\Classes\*\shell\XCE.Compress",
                Some("Icon"),
                &format!("\"{gui_s}\",0"),
            )?;
            reg_add(
                r"HKCU\Software\Classes\*\shell\XCE.Compress\command",
                None,
                &format!("\"{gui_s}\" --pack \"%1\""),
            )?;
            reg_add(
                r"HKCU\Software\Classes\Directory\shell\XCE.Compress",
                None,
                "Compress with XCE",
            )?;
            reg_add(
                r"HKCU\Software\Classes\Directory\shell\XCE.Compress",
                Some("Icon"),
                &format!("\"{gui_s}\",0"),
            )?;
            reg_add(
                r"HKCU\Software\Classes\Directory\shell\XCE.Compress\command",
                None,
                &format!("\"{gui_s}\" --pack \"%1\""),
            )?;
        }

        // 3. 選擇性將執行檔目錄加入使用者 PATH（不影響系統全域 PATH）
        let mut path_msg = "";
        if add_to_path {
            if let Some(dir) = bin_dir(&cli, &gui) {
                if !check_in_user_path(&dir) {
                    let dir_escaped = dir.to_string_lossy().replace('\'', "''");
                    let ps = format!(
                        "$d = '{dir_escaped}'; $cur = [Environment]::GetEnvironmentVariable('Path', 'User'); \
                         if ([string]::IsNullOrEmpty($cur)) {{ [Environment]::SetEnvironmentVariable('Path', $d, 'User') }} \
                         else {{ [Environment]::SetEnvironmentVariable('Path', \"$cur;$d\", 'User') }}"
                    );
                    let st = Command::new("powershell")
                        .args(["-NoProfile", "-Command", &ps])
                        .status()
                        .context("更新使用者 PATH 失敗")?;
                    if st.success() {
                        path_msg = " + added to user PATH (open a new terminal to use `xce`)";
                    }
                }
            }
        }

        notify_shell_change();
        Ok(format!(
            "Registered .xce global association (HKCU, no admin required){path_msg}."
        ))
    }

    pub fn remove() -> Result<String> {
        reg_delete_tree(r"HKCU\Software\Classes\.xce");
        reg_delete_tree(r"HKCU\Software\Classes\XCE.Archive");
        reg_delete_tree(r"HKCU\Software\Classes\*\shell\XCE.Compress");
        reg_delete_tree(r"HKCU\Software\Classes\Directory\shell\XCE.Compress");
        notify_shell_change();
        Ok("Removed .xce file association and Explorer context menu entries.".to_string())
    }
}

#[cfg(not(target_os = "windows"))]
mod win {
    use anyhow::Result;

    use super::{locate_binaries, AssocStatus};

    pub fn status() -> AssocStatus {
        let (cli, gui) = locate_binaries();
        AssocStatus {
            supported: false,
            registered: false,
            gui_path: gui,
            cli_path: cli,
            in_user_path: false,
        }
    }

    pub fn install(_include_context_menu: bool, _add_to_path: bool) -> Result<String> {
        Ok("Global Explorer file association is currently Windows-only. On Linux/macOS, associate .xce via your desktop environment or add `xce` to PATH.".to_string())
    }

    pub fn remove() -> Result<String> {
        Ok("No Windows file association entries to remove on this OS.".to_string())
    }
}

pub fn status() -> AssocStatus {
    win::status()
}

pub fn install(include_context_menu: bool, add_to_path: bool) -> Result<String> {
    win::install(include_context_menu, add_to_path)
}

pub fn remove() -> Result<String> {
    win::remove()
}
