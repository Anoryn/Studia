//! Studia Tauri 2 桌面壳：
//! 启动时按需拉起本机 llama.cpp 模型服务（聊天 9931 / 嵌入 9932 / 重排 9933）与同目录 server.exe（3001），
//! 退出时回收自己拉起的子进程；端口已在监听则直接复用。前端通过原生 fetch 访问 127.0.0.1:3001，不自定义 IPC command。

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Deserialize;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Manager, RunEvent, WindowEvent};

const BACKEND_ADDR: &str = "127.0.0.1:3001";
/// 单实例锁：本机回环端口，第二个实例绑定失败即直接退出。
const SINGLE_INSTANCE_ADDR: &str = "127.0.0.1:39765";

/// 后端就绪的最长等待时间：超时也继续打开窗口（前端会提示「无法连接后端」并可重试）。
const BACKEND_READY_TIMEOUT: Duration = Duration::from_secs(15);

/// Windows：`CREATE_NO_WINDOW` 让被拉起的控制台程序不弹出黑框。
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

struct BackendProcess(Mutex<Option<Child>>);

/// 本壳拉起的模型服务子进程（退出时一并回收；复用的外部服务不在其中）。
struct ModelProcesses(Mutex<Vec<Child>>);

/// 持有单实例监听端口，进程存活期间不放（字段本身只用于保活）。
struct SingleInstance(#[allow(dead_code)] Mutex<Option<TcpListener>>);

#[cfg(windows)]
fn message_box(title: &str, text: &str) {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(hwnd: *mut std::ffi::c_void, text: *const u16, caption: *const u16, utype: u32) -> i32;
    }
    let to_wide = |value: &str| -> Vec<u16> {
        std::ffi::OsStr::new(value).encode_wide().chain(std::iter::once(0)).collect()
    };
    let text_w = to_wide(text);
    let title_w = to_wide(title);
    // MB_OK(0) | MB_ICONWARNING(0x30) | MB_SETFOREGROUND(0x10000)
    unsafe { MessageBoxW(std::ptr::null_mut(), text_w.as_ptr(), title_w.as_ptr(), 0x0001_0030) };
}

#[cfg(not(windows))]
fn message_box(title: &str, text: &str) {
    eprintln!("[{title}] {text}");
}

/// `%APPDATA%\Studia\config.json`（可用 `STUDIA_CONFIG` 覆盖路径）：机器相关路径放这里，不进仓库。
#[derive(Debug, Default, Deserialize)]
struct ShellConfig {
    #[serde(default, rename = "modelsDir")]
    models_dir: Option<String>,
    #[serde(default, rename = "llamaExe")]
    llama_exe: Option<String>,
}

fn env_nonempty(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn load_config() -> ShellConfig {
    let path = match env_nonempty("STUDIA_CONFIG") {
        Some(value) => PathBuf::from(value),
        None => match env_nonempty("APPDATA") {
            Some(dir) => PathBuf::from(dir).join("Studia").join("config.json"),
            None => return ShellConfig::default(),
        },
    };
    let Ok(text) = std::fs::read_to_string(&path) else {
        return ShellConfig::default();
    };
    serde_json::from_str(&text).unwrap_or_else(|error| {
        eprintln!("[studia] ignore invalid config {}: {error}", path.display());
        ShellConfig::default()
    })
}

fn port_open(port: u16) -> bool {
    let Ok(addr) = format!("127.0.0.1:{port}").parse::<SocketAddr>() else {
        return false;
    };
    TcpStream::connect_timeout(&addr, Duration::from_millis(300)).is_ok()
}

fn backend_listening() -> bool {
    port_open(3001)
}

/// 查找 llama.cpp 可执行文件：环境变量 > config.json > 应用同目录 > PATH > WindowsApps。
fn find_llama_exe(app_dir: &Path, config: &ShellConfig) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(value) = env_nonempty("STUDIA_LLAMA_EXE").or_else(|| env_nonempty("STUDIA_LLAMA_BIN")) {
        candidates.push(PathBuf::from(value));
    }
    if let Some(value) = config.llama_exe.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        candidates.push(PathBuf::from(value));
    }
    for name in ["llama-server.exe", "llama.exe"] {
        candidates.push(app_dir.join(name));
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            for name in ["llama-server.exe", "llama-server", "llama.exe", "llama"] {
                candidates.push(dir.join(name));
            }
        }
    }
    #[cfg(windows)]
    if let Some(local) = env_nonempty("LOCALAPPDATA") {
        candidates.push(PathBuf::from(local).join(r"Microsoft\WindowsApps\llama.exe"));
    }
    candidates.into_iter().find(|path| path.is_file())
}

/// 模型根目录：环境变量 > config.json > 应用同目录 models > 上一级目录 models（仓库布局 bin/..）。
fn find_models_dir(app_dir: &Path, config: &ShellConfig) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(value) = env_nonempty("STUDIA_MODELS_DIR") {
        candidates.push(PathBuf::from(value));
    }
    if let Some(value) = config.models_dir.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        candidates.push(PathBuf::from(value));
    }
    candidates.push(app_dir.join("models"));
    if let Some(parent) = app_dir.parent() {
        candidates.push(parent.join("models"));
    }
    candidates.into_iter().find(|path| path.is_dir())
}

/// 在模型目录（最多两层）里按文件名关键词找 GGUF。
fn find_gguf(dir: &Path, keywords: &[&str], exclude: &[&str]) -> Option<PathBuf> {
    let mut stack: Vec<(PathBuf, usize)> = vec![(dir.to_path_buf(), 0)];
    while let Some((current, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&current) else {
            continue;
        };
        let mut paths: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
        paths.sort();
        for path in paths {
            if path.is_dir() {
                if depth < 2 {
                    stack.push((path, depth + 1));
                }
                continue;
            }
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("")
                .to_lowercase();
            if !name.ends_with(".gguf") {
                continue;
            }
            if exclude.iter().any(|word| name.contains(word)) {
                continue;
            }
            if keywords.iter().any(|word| name.contains(word)) {
                return Some(path);
            }
        }
    }
    None
}

fn spawn_hidden(program: &Path, args: &[String], log_file: Option<&Path>) -> std::io::Result<Child> {
    let mut command = Command::new(program);
    command.args(args).stdin(Stdio::null());
    match log_file.and_then(|path| {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        std::fs::File::create(path).ok()
    }) {
        Some(file) => {
            let err = file.try_clone().ok();
            command.stdout(Stdio::from(file));
            command.stderr(err.map(Stdio::from).unwrap_or_else(Stdio::null));
        }
        None => {
            command.stdout(Stdio::null()).stderr(Stdio::null());
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command.spawn()
}

/// 按需拉起一个 llama-server；端口已监听（复用）或文件缺失（跳过）时返回 None。
fn start_model(
    key: &str,
    title: &str,
    port: u16,
    alias: &str,
    model: &Path,
    extra: &[&str],
    ctx: u32,
    llama: &Path,
    log_dir: &Path,
) -> Option<Child> {
    if port_open(port) {
        eprintln!("[studia] {title} already listening on {port}, reuse it");
        return None;
    }
    let args: Vec<String> = vec![
        "serve".into(),
        "--model".into(),
        model.display().to_string(),
        "--alias".into(),
        alias.into(),
        "--host".into(),
        "127.0.0.1".into(),
        "--port".into(),
        port.to_string(),
        "-c".into(),
        ctx.to_string(),
        "--parallel".into(),
        "1".into(),
        "-ngl".into(),
        "99".into(),
    ]
    .into_iter()
    .chain(extra.iter().map(|arg| arg.to_string()))
    .collect();
    let log_file = log_dir.join(format!("{key}.log"));
    match spawn_hidden(llama, &args, Some(&log_file)) {
        Ok(child) => {
            eprintln!("[studia] started {title} on {port} (pid {})", child.id());
            Some(child)
        }
        Err(error) => {
            eprintln!("[studia] failed to start {title} ({}): {error}", llama.display());
            None
        }
    }
}

/// 启动时按需补齐三个模型服务：已有端口复用；缺 llama / 模型文件则跳过，后端照常启动。
/// 上下文、槽位与额外参数对齐 `scripts/launch.ps1`。
fn spawn_models(app_dir: &Path) -> Vec<Child> {
    let config = load_config();
    let mut children = Vec::new();

    let Some(llama) = find_llama_exe(app_dir, &config) else {
        eprintln!("[studia] llama.cpp executable not found, skip starting local models");
        return children;
    };
    let Some(models_dir) = find_models_dir(app_dir, &config) else {
        eprintln!("[studia] models directory not found, skip starting local models");
        return children;
    };

    let port_of = |name: &str, default: u16| -> u16 {
        env_nonempty(name).and_then(|value| value.parse().ok()).unwrap_or(default)
    };
    let chat_port = port_of("STUDIA_CHAT_PORT", 9931);
    let embed_port = port_of("STUDIA_EMBED_PORT", 9932);
    let rerank_port = port_of("STUDIA_RERANK_PORT", 9933);
    let log_dir = app_dir.join("logs");

    let model_path = |env_name: &str, keywords: &[&str], exclude: &[&str]| -> Option<PathBuf> {
        if let Some(value) = env_nonempty(env_name) {
            let path = PathBuf::from(value);
            if path.is_file() {
                return Some(path);
            }
        }
        find_gguf(&models_dir, keywords, exclude)
    };

    // 聊天模型：--jinja --reasoning-budget 0，有 mmproj 则启用图片输入
    if let Some(chat) = model_path("CHAT_MODEL_PATH", &["gemma-4-12b", "gemma4-12b"], &["mmproj"]) {
        let alias = env_nonempty("CHAT_MODEL").unwrap_or_else(|| "google/gemma-4-12B-it-qat-q4_0-gguf:Q4_0".into());
        let mmproj = env_nonempty("CHAT_MMPROJ_PATH")
            .map(PathBuf::from)
            .filter(|path| path.is_file())
            .or_else(|| {
                let dir = chat.parent()?;
                std::fs::read_dir(dir)
                    .ok()?
                    .flatten()
                    .map(|entry| entry.path())
                    .find(|path| {
                        path.file_name()
                            .and_then(|name| name.to_str())
                            .map(|name| {
                                let lower = name.to_lowercase();
                                lower.contains("mmproj") && lower.ends_with(".gguf")
                            })
                            .unwrap_or(false)
                    })
            });
        let mut extra: Vec<&str> = vec!["--jinja", "--reasoning-budget", "0"];
        let mmproj_text = mmproj.as_ref().map(|path| path.display().to_string());
        if let Some(text) = mmproj_text.as_deref() {
            extra.push("--mmproj");
            extra.push(text);
        }
        if let Some(child) = start_model("chat", "chat model", chat_port, &alias, &chat, &extra, 8192, &llama, &log_dir) {
            children.push(child);
        }
    } else {
        eprintln!("[studia] chat model file not found under {}", models_dir.display());
    }

    // 嵌入模型：物理 batch 2048，pooling cls
    if let Some(embed) = model_path("EMBED_MODEL_PATH", &["bge-m3"], &[]) {
        let alias = env_nonempty("EMBED_MODEL").unwrap_or_else(|| "bge-m3".into());
        let extra = ["-b", "2048", "-ub", "2048", "--embedding", "--pooling", "cls"];
        if let Some(child) = start_model("embed", "embed model", embed_port, &alias, &embed, &extra, 4096, &llama, &log_dir) {
            children.push(child);
        }
    } else {
        eprintln!("[studia] embed model file not found under {}", models_dir.display());
    }

    // 重排模型：--reranking
    if let Some(rerank) = model_path("RERANK_MODEL_PATH", &["bge-reranker"], &[]) {
        let alias = env_nonempty("RERANK_MODEL").unwrap_or_else(|| "bge-reranker-v2-m3".into());
        let extra = ["--reranking"];
        if let Some(child) = start_model("rerank", "rerank model", rerank_port, &alias, &rerank, &extra, 4096, &llama, &log_dir) {
            children.push(child);
        }
    } else {
        eprintln!("[studia] rerank model file not found under {}", models_dir.display());
    }

    children
}

/// 按优先级查找后端可执行文件：
/// 1. 环境变量 `STUDIA_SERVER_EXE`；
/// 2. 应用 exe 同目录 `server.exe`（安装包 / release 产物）；
/// 3. 应用 exe 上级目录 `server.exe`（开发布局 bin/ 的上一级）。
fn find_server_exe(app_dir: &Path) -> Option<PathBuf> {
    if let Some(value) = env_nonempty("STUDIA_SERVER_EXE") {
        let path = PathBuf::from(value);
        if path.is_file() {
            return Some(path);
        }
    }

    let mut candidates = vec![
        app_dir.join("server.exe"),
        app_dir.join("server").join("server.exe"),
        app_dir.join("resources").join("server.exe"),
    ];
    if let Some(parent) = app_dir.parent() {
        candidates.push(parent.join("server.exe"));
    }
    candidates.into_iter().find(|candidate| candidate.is_file())
}

/// 探测 3001 上监听的进程是不是 Studia 后端（读 /health 的 JSON）。
fn is_studia_backend() -> bool {
    let Ok(addr) = BACKEND_ADDR.parse::<SocketAddr>() else {
        return false;
    };
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(400)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(800)));
    let request = "GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n";
    if stream.write_all(request.as_bytes()).is_err() {
        return false;
    }
    let mut body = String::new();
    let _ = stream.read_to_string(&mut body);
    body.contains("\"status\":\"ok\"") && body.contains("\"embed_model\"")
}

fn spawn_backend(app_dir: &Path) -> Option<Child> {
    if backend_listening() {
        if is_studia_backend() {
            eprintln!("[studia] backend already listening on {BACKEND_ADDR}, reuse it");
            return None;
        }
        let text = format!(
            "端口 3001 已被其他程序占用，Studia 后端无法启动。\n\n请关闭占用 3001 端口的程序后重新打开 Studia。"
        );
        eprintln!("[studia] port 3001 is occupied by another program");
        message_box("Studia 启动失败", &text);
        return None;
    }

    let Some(exe) = find_server_exe(app_dir) else {
        eprintln!("[studia] server.exe not found next to app; start the backend manually");
        message_box(
            "Studia 启动失败",
            "未找到 server.exe（应与 Studia.exe 位于同一目录），请重新安装 Studia。",
        );
        return None;
    };

    let mut command = Command::new(&exe);
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    // 开发布局（bin/ 的上一级就是仓库根，且有 Studia.bat）：优先用仓库根的 data\studia.db，
    // 这样直接双击 bin\Studia.exe 与用 Studia.bat 启动看到的是同一份数据。
    if env_nonempty("STUDIA_DB_PATH").is_none() {
        if let Some(parent) = app_dir.parent() {
            if parent.join("Studia.bat").is_file() && parent.join("data").is_dir() {
                command.current_dir(parent);
                command.env("STUDIA_DB_PATH", parent.join("data").join("studia.db"));
            }
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }

    match command.spawn() {
        Ok(child) => {
            eprintln!("[studia] spawned backend: {}", exe.display());
            Some(child)
        }
        Err(error) => {
            eprintln!("[studia] failed to spawn backend {}: {error}", exe.display());
            message_box(
                "Studia 启动失败",
                &format!("后端程序启动失败：{error}\n请确认安装目录可访问后重试。"),
            );
            None
        }
    }
}

/// 轮询等待后端开始监听（最多 `BACKEND_READY_TIMEOUT`），避免窗口首屏请求撞上「后端还没起来」。
fn wait_for_backend() -> bool {
    let started = Instant::now();
    while started.elapsed() < BACKEND_READY_TIMEOUT {
        if backend_listening() {
            eprintln!("[studia] backend ready in {} ms", started.elapsed().as_millis());
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    eprintln!("[studia] backend did not become ready within {BACKEND_READY_TIMEOUT:?}");
    message_box(
        "Studia 后端未就绪",
        "后端服务在 15 秒内没有就绪，界面可能无法加载数据。\n请查看安装目录下 logs 文件夹，或稍后重启应用。",
    );
    false
}

fn stop_children(children: &mut Vec<Child>) {
    for mut child in children.drain(..) {
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// 安装更新前由前端调用：先结束本壳拉起的 server.exe 与模型进程，
/// 否则 Windows 安装包覆盖安装目录里的 server.exe 时会报「无法打开要写入的文件」。
#[tauri::command]
fn prepare_for_update(
    backend: tauri::State<'_, BackendProcess>,
    models: tauri::State<'_, ModelProcesses>,
) {
    if let Ok(mut guard) = backend.0.lock() {
        if let Some(mut child) = guard.take() {
            let _ = child.kill();
            let _ = child.wait();
            eprintln!("[studia] backend stopped for update");
        }
    }
    if let Ok(mut guard) = models.0.lock() {
        stop_children(&mut guard);
    }
    // 给 Windows 一点时间释放 exe 文件句柄，再让安装程序覆盖文件。
    std::thread::sleep(Duration::from_millis(350));
}

/// 更新安装失败后由前端调用：把 `prepare_for_update` 停掉的模型与后端服务重新拉起。
/// 返回后端当前是否在运行（复用已在监听的端口也算运行）。
#[tauri::command]
fn resume_services_after_update_failure(
    backend: tauri::State<'_, BackendProcess>,
    models: tauri::State<'_, ModelProcesses>,
) -> bool {
    let app_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));

    if let Ok(mut guard) = models.0.lock() {
        if guard.is_empty() {
            *guard = spawn_models(&app_dir);
        }
    }
    let mut backend_running = false;
    if let Ok(mut guard) = backend.0.lock() {
        if guard.is_none() {
            *guard = spawn_backend(&app_dir);
        }
        backend_running = guard.is_some();
    }
    backend_running || backend_listening()
}

fn show_main_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// 系统托盘：左键显示主窗口；右键菜单「显示主窗口 / 退出」。
fn setup_tray(app: &tauri::App) -> tauri::Result<()> {
    let show_item = MenuItem::with_id(app, "show", "显示主窗口", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", "退出 Studia", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show_item, &quit_item])?;
    let mut builder = TrayIconBuilder::with_id("main-tray")
        .tooltip("Studia 本地 AI 学习工作台")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "show" => show_main_window(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }
    builder.build(app)?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // 单实例：已有实例占用锁端口时直接退出，避免重复开窗。
    let instance = TcpListener::bind(SINGLE_INSTANCE_ADDR).ok();
    if instance.is_none() {
        eprintln!("[studia] another instance is already running, exit");
        return;
    }

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_store::Builder::new().build())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .invoke_handler(tauri::generate_handler![
            prepare_for_update,
            resume_services_after_update_failure
        ])
        .setup(move |app| {
            let app_dir = std::env::current_exe()
                .ok()
                .and_then(|exe| exe.parent().map(Path::to_path_buf))
                .unwrap_or_else(|| PathBuf::from("."));

            // 托盘可用时：关窗只隐藏到托盘（保持提醒轮询与模型服务运行），真正退出走托盘菜单。
            // 托盘创建失败时：不拦截关窗，否则用户既无托盘菜单、Alt+F4 也被吞，只能强杀进程
            // （强杀会跳过 RunEvent::Exit 的后端/模型回收，造成端口占用残留）。
            let tray_ready = Arc::new(Mutex::new(setup_tray(app).is_ok()));
            if !*tray_ready.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) {
                eprintln!("[studia] tray setup failed; closing the window will exit the app");
            }

            if let Some(window) = app.get_webview_window("main") {
                let target = window.clone();
                let tray_ready = Arc::clone(&tray_ready);
                window.on_window_event(move |event| {
                    if let WindowEvent::CloseRequested { api, .. } = event {
                        let has_tray = *tray_ready
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        if has_tray {
                            api.prevent_close();
                            let _ = target.hide();
                            eprintln!("[studia] main window hidden to tray");
                        }
                        // 无托盘时不 prevent_close：窗口关闭 → Tauri 正常退出 → RunEvent::Exit 回收子进程。
                    }
                });
            }

            // 模型服务不阻塞窗口：先拉起（加载需要几十秒），随后启动后端并等待 3001 就绪。
            let models = spawn_models(&app_dir);
            let backend = spawn_backend(&app_dir);
            if backend.is_some() {
                wait_for_backend();
            }
            app.manage(ModelProcesses(Mutex::new(models)));
            app.manage(BackendProcess(Mutex::new(backend)));
            app.manage(SingleInstance(Mutex::new(instance)));
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building Studia tauri application");

    app.run(|app_handle, event| {
        if let RunEvent::Exit = event {
            if let Some(state) = app_handle.try_state::<BackendProcess>() {
                if let Ok(mut guard) = state.0.lock() {
                    if let Some(mut child) = guard.take() {
                        let _ = child.kill();
                        let _ = child.wait();
                        eprintln!("[studia] backend stopped");
                    }
                }
            }
            if let Some(state) = app_handle.try_state::<ModelProcesses>() {
                if let Ok(mut guard) = state.0.lock() {
                    let count = guard.len();
                    stop_children(&mut guard);
                    if count > 0 {
                        eprintln!("[studia] stopped {count} model process(es)");
                    }
                }
            }
        }
    });
}