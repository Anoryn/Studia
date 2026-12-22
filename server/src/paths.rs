//! 运行期路径解析：数据默认锚定 exe 所在目录（debug 未设环境变量时为仓库根 data/）。

use std::path::{Component, Path, PathBuf};

/// exe 所在目录；`current_exe()` 失败时退化为 CWD（不 panic）。
pub fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
}

/// 把 `relative` 挂到 `base_dir`；绝对路径原样返回。顺带丢弃 `.` / 消解 `..`，只为日志干净。
pub fn resolve_under(base_dir: &Path, relative: &str) -> PathBuf {
    let candidate = Path::new(relative);
    if candidate.is_absolute() {
        return candidate.to_path_buf();
    }

    let mut resolved = base_dir.to_path_buf();
    for component in candidate.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                resolved.pop();
            }
            Component::Normal(part) => resolved.push(part),
            other => resolved.push(other.as_os_str()),
        }
    }
    resolved
}

pub fn default_under_exe(relative: &str) -> String {
    resolve_under(&exe_dir(), relative)
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// 串行化会改写进程 CWD 的测试（`set_current_dir` 是进程级状态）。
    static CWD_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn resolves_relative_path_under_the_given_base() {
        let base = Path::new("C:/apps/studia");

        assert_eq!(
            resolve_under(base, "data/studia.db"),
            base.join("data").join("studia.db")
        );
    }

    #[test]
    fn strips_leading_dot_slash() {
        let base = Path::new("C:/apps/studia");

        assert_eq!(
            resolve_under(base, "./data/studia.db"),
            base.join("data").join("studia.db")
        );
    }

    #[test]
    fn keeps_absolute_paths_untouched() {
        let base = Path::new("C:/apps/studia");
        let absolute = if cfg!(windows) {
            "D:/studia-data/studia.db"
        } else {
            "/var/lib/studia/studia.db"
        };

        assert_eq!(
            resolve_under(base, absolute),
            PathBuf::from(absolute),
            "绝对路径不应被基准目录改写"
        );
    }

    #[test]
    fn collapses_parent_dir_segments() {
        let base = Path::new("C:/apps/studia");

        assert_eq!(
            resolve_under(base, "./data/../data/studia.db"),
            base.join("data").join("studia.db")
        );
    }

    #[test]
    fn defaults_sit_next_to_the_executable() {
        let base = exe_dir();
        assert!(
            base.is_absolute(),
            "exe 目录应为绝对路径，实际是 {}",
            base.display()
        );

        assert_eq!(
            PathBuf::from(default_under_exe(crate::DEFAULT_DB_FILE_REL)),
            base.join("data").join("studia.db")
        );
    }

    /// 回归点：CWD 切到别处时默认值仍解析到 exe 旁，而非 `System32`。
    #[test]
    fn defaults_follow_the_executable_even_when_cwd_is_elsewhere() {
        let _guard = CWD_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

        let original = std::env::current_dir().expect("failed to read the original cwd");
        let elsewhere = std::env::temp_dir();

        std::env::set_current_dir(&elsewhere).expect("failed to switch cwd to the temp dir");

        let sqlite = PathBuf::from(default_under_exe(crate::DEFAULT_DB_FILE_REL));

        // 先恢复 CWD 再断言：断言失败也不能把 CWD 留在临时目录里污染其它测试。
        std::env::set_current_dir(&original).expect("failed to restore the original cwd");

        let base = exe_dir();
        assert_eq!(sqlite, base.join("data").join("studia.db"));
        assert!(
            sqlite.is_absolute(),
            "解析结果必须是绝对路径，否则换目录启动仍会漂移"
        );
        assert!(
            !sqlite.starts_with(&elsewhere),
            "不应落到 CWD（{}）下面",
            elsewhere.display()
        );
    }
}
