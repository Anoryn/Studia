//! 路径安全守卫：拦截会破坏本应用数据或系统安全的目标，同时保留「用户在系统对话框自选路径」的能力。
//!
//! 威胁模型：后端虽只监听回环地址且有 Origin 守卫，但同源脚本注入或拿到 Bearer token 的本机进程，
//! 可通过文件读写 / 备份导出接口覆盖任意文件（启动项、hosts、数据库本体）。所有接受外部路径的
//! 接口都必须经过这里的校验。

use std::path::{Component, Path, PathBuf};

use crate::error::AppError;

/// 由运行时数据路径构造的路径守卫（廉价克隆，随 AppState 共享）。
#[derive(Clone, Debug)]
pub struct PathGuard {
    /// 严禁读写的精确文件（数据库本体、WAL/SHM、当前可执行文件）。
    protected_files: Vec<PathBuf>,
    /// 严禁读写的目录（数据目录、备份目录、系统目录、开机启动项）。
    protected_dirs: Vec<PathBuf>,
}

impl PathGuard {
    /// 从数据库路径与备份目录构造守卫；系统敏感目录按当前平台自动纳入。
    pub fn new(db_path: Option<&Path>, backups_dir: Option<&Path>) -> Self {
        let mut files = Vec::new();
        let mut dirs = Vec::new();

        // 数据库本体及其 SQLite 伴随文件：覆盖这些会造成数据永久丢失。
        if let Some(db) = db_path {
            files.push(db.to_path_buf());
            for suffix in ["-wal", "-shm", "-journal"] {
                let mut name = db.as_os_str().to_os_string();
                name.push(suffix);
                files.push(PathBuf::from(name));
            }
            if let Some(parent) = db.parent() {
                if !parent.as_os_str().is_empty() {
                    dirs.push(parent.to_path_buf());
                }
            }
        }
        if let Some(dir) = backups_dir {
            dirs.push(dir.to_path_buf());
        }

        // 当前可执行文件：防止覆盖 server.exe / Studia.exe 自身。
        if let Ok(exe) = std::env::current_exe() {
            files.push(exe);
        }

        // 系统敏感位置：启动项、系统目录、hosts。仅做拦截，不影响用户文档 / U 盘等自选路径。
        #[cfg(windows)]
        {
            if let Some(root) = std::env::var_os("SystemRoot") {
                let root = PathBuf::from(root);
                files.push(root.join("System32").join("drivers").join("etc").join("hosts"));
                dirs.push(root);
            }
            if let Some(pf) = std::env::var_os("ProgramFiles") {
                dirs.push(PathBuf::from(pf));
            }
            if let Some(pf) = std::env::var_os("ProgramFiles(x86)") {
                dirs.push(PathBuf::from(pf));
            }
            if let Some(appdata) = std::env::var_os("APPDATA") {
                dirs.push(
                    PathBuf::from(appdata)
                        .join("Microsoft")
                        .join("Windows")
                        .join("Start Menu")
                        .join("Programs")
                        .join("Startup"),
                );
            }
            if let Some(programdata) = std::env::var_os("ProgramData") {
                dirs.push(
                    PathBuf::from(programdata)
                        .join("Microsoft")
                        .join("Windows")
                        .join("Start Menu")
                        .join("Programs")
                        .join("Startup"),
                );
            }
        }
        #[cfg(not(windows))]
        {
            dirs.push(PathBuf::from("/etc"));
            dirs.push(PathBuf::from("/usr"));
            files.push(PathBuf::from("/etc/hosts"));
        }

        Self { protected_files: files, protected_dirs: dirs }
    }

    /// 通用文本读写路径校验：拒绝危险目标，返回规范化后的路径。
    pub fn check_text_path(&self, raw: &str) -> Result<PathBuf, AppError> {
        let path = self.normalize_user_path(raw)?;
        self.reject_dangerous(&path, true)?;
        Ok(path)
    }

    /// 备份导出目标校验：允许自选位置，但禁止覆盖数据库本体、备份目录与系统文件。
    pub fn check_export_target(&self, raw: &str) -> Result<PathBuf, AppError> {
        let path = self.normalize_user_path(raw)?;
        self.reject_dangerous(&path, true)?;
        Ok(path)
    }

    /// 知识库摄入源校验：拒绝数据库本体 / 备份快照 / 系统敏感文件。
    /// 知识库匿名可检索，若允许把 studia.db 本身摄入，会经分块后泄露账号哈希与 API Key。
    pub fn check_ingest_source(&self, raw: &str) -> Result<PathBuf, AppError> {
        let path = self.normalize_user_path(raw)?;
        self.reject_dangerous(&path, true)?;
        Ok(path)
    }

    /// 归档导入源校验：只允许外部 `.json` 数据归档，
    /// 并拒绝数据库本体、数据目录 / 备份目录与系统敏感路径。
    pub fn check_restore_source(&self, raw: &str) -> Result<PathBuf, AppError> {
        let path = self.normalize_user_path(raw)?;
        let is_supported = path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.eq_ignore_ascii_case("json"))
            .unwrap_or(false);
        if !is_supported {
            return Err(AppError::bad_request("归档文件必须是 .json 文件"));
        }
        for protected in &self.protected_files {
            if compare_key(&path) == compare_key(protected) {
                return Err(AppError::bad_request("不能把当前数据库作为导入源"));
            }
        }
        self.reject_dangerous(&path, true)?;
        Ok(path)
    }

    fn normalize_user_path(&self, raw: &str) -> Result<PathBuf, AppError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(AppError::bad_request("文件路径不能为空"));
        }
        if trimmed.len() > 1024 {
            return Err(AppError::bad_request("文件路径过长"));
        }
        if trimmed.contains('\0') {
            return Err(AppError::bad_request("文件路径包含非法字符"));
        }
        // `\\?\` 设备命名空间会绕过 Win32 路径规范化，是经典越界手法，一律拒绝。
        if trimmed.starts_with("\\\\?\\") || trimmed.starts_with("//?/") {
            return Err(AppError::bad_request("不支持设备命名空间路径"));
        }
        // 管理共享（C$ / ADMIN$ / IPC$）用于远程访问系统盘，拒绝。
        if is_admin_share(trimmed) {
            return Err(AppError::bad_request("不支持管理共享路径"));
        }

        let candidate = Path::new(trimmed);
        let absolute = if candidate.is_absolute() {
            candidate.to_path_buf()
        } else {
            std::env::current_dir()
                .map_err(|error| AppError::internal(anyhow::anyhow!("读取工作目录失败：{error}")))?
                .join(candidate)
        };
        let lexical = normalize_lexical(&absolute);
        // 已存在的路径用 canonicalize 解析符号链接 / junction，避免「表面安全、实际越界」。
        let resolved = std::fs::canonicalize(&lexical)
            .map(strip_verbatim)
            .unwrap_or(lexical);
        Ok(resolved)
    }

    /// 统一危险目标判定。`include_dirs` 为 true 时同时禁止受保护目录（文件读写 / 导出场景）。
    fn reject_dangerous(&self, path: &Path, include_dirs: bool) -> Result<(), AppError> {
        for protected in &self.protected_files {
            if compare_key(path) == compare_key(protected) {
                return Err(AppError::bad_request("目标为受保护的系统或应用文件，禁止操作"));
            }
        }
        if include_dirs {
            for dir in &self.protected_dirs {
                if is_within(path, dir) {
                    return Err(AppError::bad_request("目标位于受保护的目录，禁止操作"));
                }
            }
        }
        Ok(())
    }
}

/// 词法规范化：消解 `.` / `..`（不访问文件系统），保留盘符与根目录。
fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Prefix(_) | Component::RootDir | Component::Normal(_) => {
                out.push(component.as_os_str());
            }
        }
    }
    out
}

/// Windows `canonicalize` 返回的 `\\?\` 前缀会破坏路径比较，统一剥离。
fn strip_verbatim(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix("\\\\?\\") {
        PathBuf::from(rest)
    } else {
        path
    }
}

/// 比较用的规范化键：统一斜杠与大小写（Windows 文件系统大小写不敏感）。
fn compare_key(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/").to_lowercase()
}

/// `path` 是否位于 `dir` 之内（含等于）。
fn is_within(path: &Path, dir: &Path) -> bool {
    let p = compare_key(path);
    let d = compare_key(dir).trim_end_matches('/').to_string();
    p == d || p.starts_with(&format!("{d}/"))
}

/// UNC 管理共享（`\\host\C$`、`\\host\ADMIN$` 等）。
fn is_admin_share(raw: &str) -> bool {
    if !(raw.starts_with("\\\\") || raw.starts_with("//")) {
        return false;
    }
    raw.split(['\\', '/'])
        .nth(3)
        .map(|share| share.ends_with('$'))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guard() -> PathGuard {
        let db = Path::new("C:/apps/studia/data/studia.db");
        let backups = Path::new("C:/apps/studia/data/backups");
        PathGuard::new(Some(db), Some(backups))
    }

    #[test]
    fn allows_normal_user_paths() {
        let guard = guard();
        let path = guard
            .check_text_path("C:/Users/me/Documents/export.md")
            .expect("normal path should pass");
        assert!(path.ends_with("export.md"));
    }

    #[test]
    fn rejects_database_and_backup_targets() {
        let guard = guard();
        assert!(guard.check_text_path("C:/apps/studia/data/studia.db").is_err());
        assert!(guard.check_text_path("C:/apps/studia/data/studia.db-wal").is_err());
        assert!(guard.check_text_path("C:/apps/studia/data/backups/manual-1.db").is_err());
        // 词法绕过：`data/../data/studia.db` 规范化后仍应被拦。
        assert!(guard.check_text_path("C:/apps/studia/data/../data/studia.db").is_err());
    }

    #[test]
    fn rejects_device_paths_and_admin_shares() {
        let guard = guard();
        assert!(guard.check_text_path("\\\\?\\C:\\Users\\me\\x.txt").is_err());
        assert!(guard.check_export_target("\\\\localhost\\C$\\Windows\\x.txt").is_err());
        assert!(guard.check_text_path("  ").is_err());
        assert!(guard.check_text_path("a\0b").is_err());
    }

    #[test]
    fn ingest_rejects_database_and_system_files() {
        let guard = guard();
        assert!(guard.check_ingest_source("C:/apps/studia/data/studia.db").is_err());
        assert!(guard.check_ingest_source("C:/apps/studia/data/backups/studia-2026.db").is_err());
        // 普通学习资料可正常摄入。
        assert!(guard.check_ingest_source("D:/notes/高等数学.md").is_ok());
    }

    #[test]
    fn restore_allows_external_json_but_rejects_self() {
        let guard = guard();
        assert!(guard.check_restore_source("D:/backup/studia-archive.json").is_ok());
        assert!(guard.check_restore_source("D:/backup/studia-1.db").is_err());
        assert!(guard.check_restore_source("C:/apps/studia/data/studia.db").is_err());
        assert!(guard.check_restore_source("C:/apps/studia/data/archive.json").is_err());
        assert!(guard.check_restore_source("D:/backup/note.txt").is_err());
    }
}
