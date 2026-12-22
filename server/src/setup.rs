//! GET /api/setup/detect：首启向导环境检测（显卡 / llama / 模型文件 / 服务探活，只返回布尔结果）。

use std::path::PathBuf;
use std::process::Command;

use axum::{extract::State, routing::get, Json, Router};
use serde_json::{json, Value};

use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new().route("/api/setup/detect", get(detect))
}

async fn detect(State(state): State<AppState>) -> Json<Value> {
    let services = state.services.probe_all().await;
    let services_view = crate::services::public_view(&services);

    let gpu = tokio::task::spawn_blocking(detect_gpu)
        .await
        .unwrap_or(Value::Null);
    let llama_available = tokio::task::spawn_blocking(find_llama)
        .await
        .unwrap_or(false);
    let models = tokio::task::spawn_blocking(detect_models)
        .await
        .unwrap_or_else(|_| missing_models());

    Json(json!({
        "platform": std::env::consts::OS,
        "gpu": gpu,
        "llama": { "found": llama_available },
        "models": models,
        "services": services_view,
    }))
}

/// 通过 `nvidia-smi` 判断是否有 NVIDIA 独显，只返回显存大小（GB）。
fn detect_gpu() -> Value {
    let Ok(output) = Command::new("nvidia-smi")
        .args([
            "--query-gpu=memory.total",
            "--format=csv,noheader,nounits",
        ])
        .output()
    else {
        return Value::Null;
    };
    if !output.status.success() {
        return Value::Null;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let Some(vram_mb) = stdout
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .and_then(|line| line.parse::<u64>().ok())
    else {
        return Value::Null;
    };
    json!({
        "available": true,
        "vramGb": (vram_mb as f64 / 1024.0 * 10.0).round() / 10.0,
    })
}

fn find_in_path(names: &[&str]) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    for dir in std::env::split_paths(&path_var) {
        for name in names {
            if dir.join(name).is_file() {
                return true;
            }
        }
    }
    false
}

/// `%APPDATA%\Studia\config.json`（可用 `STUDIA_CONFIG` 覆盖）：桌面壳与后端共用的机器配置。
#[derive(Default, serde::Deserialize)]
struct LocalConfig {
    #[serde(default, rename = "modelsDir")]
    models_dir: Option<String>,
    #[serde(default, rename = "llamaExe")]
    llama_exe: Option<String>,
}

fn load_config() -> LocalConfig {
    let path = match std::env::var("STUDIA_CONFIG") {
        Ok(value) if !value.trim().is_empty() => PathBuf::from(value.trim()),
        _ => match std::env::var("APPDATA") {
            Ok(dir) if !dir.trim().is_empty() => PathBuf::from(dir).join("Studia").join("config.json"),
            _ => return LocalConfig::default(),
        },
    };
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// 是否找得到 llama.cpp 可执行文件：环境变量 > config.json > 应用同目录 > PATH > WindowsApps。
fn find_llama() -> bool {
    let config = load_config();
    let env_value = std::env::var("STUDIA_LLAMA_BIN")
        .or_else(|_| std::env::var("STUDIA_LLAMA_EXE"));
    if let Ok(value) = env_value {
        if PathBuf::from(value.trim()).is_file() {
            return true;
        }
    }
    if let Some(value) = config.llama_exe.as_deref() {
        if PathBuf::from(value.trim()).is_file() {
            return true;
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for name in ["llama-server.exe", "llama.exe"] {
                if dir.join(name).is_file() {
                    return true;
                }
            }
        }
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        if PathBuf::from(local).join(r"Microsoft\WindowsApps\llama.exe").is_file() {
            return true;
        }
    }
    find_in_path(&["llama-server.exe", "llama-server", "llama.exe", "llama"])
}

fn missing_models() -> Value {
    json!({
        "exists": false,
        "files": { "chat": false, "embed": false, "rerank": false, "mmproj": false },
    })
}

/// 在模型目录里检查推荐三件套 GGUF 是否齐全（只返回布尔结果，不返回路径与文件名）。
/// 目录来源：环境变量 STUDIA_MODELS_DIR > config.json modelsDir > 应用同目录 models > 上级目录 models > 当前目录 models。
fn detect_models() -> Value {
    let config = load_config();
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Ok(dir) = std::env::var("STUDIA_MODELS_DIR") {
        if !dir.trim().is_empty() {
            dirs.push(PathBuf::from(dir.trim()));
        }
    }
    if let Some(dir) = config.models_dir.as_deref() {
        if !dir.trim().is_empty() {
            dirs.push(PathBuf::from(dir.trim()));
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            dirs.push(parent.join("models"));
            if let Some(grand) = parent.parent() {
                dirs.push(grand.join("models"));
            }
        }
    }
    dirs.push(PathBuf::from("models"));
    if cfg!(debug_assertions) {
        dirs.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../models"));
    }

    let Some(dir) = dirs.into_iter().find(|candidate| candidate.is_dir()) else {
        return missing_models();
    };

    let mut chat = false;
    let mut embed = false;
    let mut rerank = false;
    let mut mmproj = false;

    let mut stack: Vec<(PathBuf, usize)> = vec![(dir, 0)];
    while let Some((current, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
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
            if name.contains("mmproj") {
                mmproj = true;
                continue;
            }
            if name.contains("gemma-4-12b") || name.contains("gemma4-12b") {
                chat = true;
            } else if name.contains("bge-m3") {
                embed = true;
            } else if name.contains("bge-reranker") {
                rerank = true;
            }
        }
    }

    json!({
        "exists": true,
        "files": { "chat": chat, "embed": embed, "rerank": rerank, "mmproj": mmproj },
    })
}
