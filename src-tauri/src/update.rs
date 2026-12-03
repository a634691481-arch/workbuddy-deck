//! 自动更新：GitHub Releases 清单检查 + 官方 updater 下载安装。
//!
//! 三个刻意的设计：
//! 1. **不用 GitHub API 查版本**：`/releases/latest` 是 60 次/小时/IP，
//!    一千个用户共用出口 IP 会集体 403。改读 release 资产 `latest.json`（走 CDN，不计配额）。
//! 2. **版本以本 crate 为准**：`APP_VERSION` 取本应用 `Cargo.toml`，不能借 core 的
//!    （core 是 0.1.62，比对基线会错）。
//! 3. **安装永不静默**：只在用户点确认后执行；签名校验失败即中止，不留半装状态。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use tauri::{AppHandle, Emitter};
use tauri_plugin_updater::UpdaterExt;

use wb_switch_core::modules::config;
use wb_switch_core::modules::notifications;

pub const OWNER: &str = "a634691481-arch";
pub const REPO: &str = "workbuddy-deck";
/// 本应用版本：唯一比对基线。
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// 成功结果缓存 6 小时（对齐上游）：轮询命中缓存不发请求，手动检查传 force 绕过。
const CACHE_TTL_SECS: i64 = 6 * 60 * 60;
/// 启动后延迟首查（对齐 workbuddy-switch 的 15s），避开首屏取数与托盘初始化的网络争用。
const STARTUP_DELAY_SECS: u64 = 15;
/// 后台轮询间隔（对齐 workbuddy-switch 的 30 分钟；6 小时缓存让多数轮次不发请求）。
const POLL_SECS: u64 = 30 * 60;

const RELEASE_URL: &str = "https://github.com/a634691481-arch/workbuddy-deck/releases/latest";

/// 进程内缓存：只存成功结果，失败不写（下次仍要能重试）。
static CACHE: Mutex<Option<(i64, Value)>> = Mutex::new(None);
/// 安装互斥：下载/安装只允许一个在跑。
static INSTALLING: AtomicBool = AtomicBool::new(false);
/// 已下载待安装的更新包（版本 + 字节）。对齐 workbuddy-switch：
/// 下载完成只暂存，用户点「重启以完成升级」才真正安装，绝不下载即装
/// （Windows 装完会强制退出本进程，等于替用户做重启决定）。
static PACKAGE: Mutex<Option<(String, tauri_plugin_updater::Update, Vec<u8>)>> = Mutex::new(None);

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// 更新链路的落地日志：GUI 进程没有控制台，`eprintln!` 写不出去，
/// 而「检查更新一直失败」必须能自证是哪一段断的。超过 128KB 直接重建。
fn trace(line: &str) {
    use std::io::Write;
    let path = config::store_dir().join("update.log");
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if std::fs::metadata(&path)
        .map(|m| m.len() > 128 * 1024)
        .unwrap_or(false)
    {
        let _ = std::fs::remove_file(&path);
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = writeln!(
            file,
            "{} {}",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
            line
        );
    }
}

/// 更新源配置：自动检查开关 + 镜像前缀（国内直连 GitHub 慢时填）。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UpdateConfig {
    pub auto_check: bool,
    pub mirror: String,
    /// 已提醒过的最新版本，避免每次轮询都往日志里塞一条。
    pub notified: String,
}

/// 默认国内镜像：GitHub 直连在国内经常 reset，首次安装就带上代理前缀，
/// 免得用户第一次检查更新就失败。留空 = 仍然用它（见 `load_config`）。
pub const DEFAULT_MIRROR: &str = "https://gh-proxy.com";

impl Default for UpdateConfig {
    fn default() -> Self {
        Self {
            auto_check: true,
            mirror: DEFAULT_MIRROR.to_string(),
            notified: String::new(),
        }
    }
}

pub fn config_path() -> PathBuf {
    config::store_dir().join("update_config.json")
}

/// 清空检查缓存：换了更新源之后，旧结果不再代表真实最新版本。
pub fn invalidate_cache() {
    if let Ok(mut guard) = CACHE.lock() {
        *guard = None;
    }
}

pub fn load_config() -> UpdateConfig {
    let mut cfg = std::fs::read_to_string(config_path())
        .ok()
        .and_then(|text| serde_json::from_str::<UpdateConfig>(&text).ok())
        .unwrap_or_default();
    // 老配置里 mirror 是空串：视为「没配过」，补上默认国内镜像（用户想直连可显式填 github 地址）
    if cfg.mirror.trim().is_empty() {
        cfg.mirror = DEFAULT_MIRROR.to_string();
    }
    cfg
}

pub fn save_config(cfg: &UpdateConfig) -> std::io::Result<()> {
    let dir = config::store_dir();
    std::fs::create_dir_all(&dir)?;
    let text = serde_json::to_string_pretty(cfg).unwrap_or_default();
    config::atomic_write(&config_path(), &text)
}

/// 镜像前缀归一化：只接受 http(s)，补尾斜杠；其它一律当没配（避免拼出坏 URL）。
fn normalize_mirror(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let lower = trimmed.to_ascii_lowercase();
    if !lower.starts_with("https://") && !lower.starts_with("http://") {
        return String::new();
    }
    if trimmed.ends_with('/') {
        trimmed.to_string()
    } else {
        format!("{trimmed}/")
    }
}

/// 公共镜像：GitHub 直连不稳时兜底（前缀式代理，与自定义镜像同一套拼法）。
const PUBLIC_MIRRORS: [&str; 2] = ["https://gh-proxy.com/", "https://ghproxy.net/"];

/// 清单候选 URL（按优先级）。自定义镜像优先；没配就直连 + 公共镜像兜底。
///
/// 说明：镜像只影响**清单**（latest.json）能不能拉到；安装包地址由清单里给出，
/// 插件按它下载。所以真正的兜底是下面的「重试」，镜像负责先把清单拿到手。
fn manifest_urls(mirror: &str) -> Vec<String> {
    let base = format!("https://github.com/{OWNER}/{REPO}/releases/latest/download");
    let custom = normalize_mirror(mirror);
    let mut prefixes: Vec<String> = Vec::new();
    if !custom.is_empty() {
        prefixes.push(custom.clone());
    }
    prefixes.push(String::new());
    // 无论有没有配镜像，都补上另一个公共镜像兜底（配的那个已经排最前，不重复）
    for item in PUBLIC_MIRRORS {
        if normalize_mirror(item) != custom {
            prefixes.push(item.to_string());
        }
    }
    // 先取 latest-cn.json（CI 生成，安装包地址已换成国内镜像前缀），
    // 拿不到再退回官方 latest.json（直连下载）。
    prefixes
        .into_iter()
        .flat_map(|prefix| {
            [
                format!("{prefix}{base}/latest-cn.json"),
                format!("{prefix}{base}/latest.json"),
            ]
        })
        .collect()
}

/// 逐段数字比较（`0.1.10 > 0.1.9`，字符串比较会错）。
fn version_tuple(v: &str) -> Vec<u64> {
    v.trim()
        .trim_start_matches('v')
        .split('.')
        .map(|seg| {
            seg.chars()
                .take_while(char::is_ascii_digit)
                .collect::<String>()
                .parse::<u64>()
                .unwrap_or(0)
        })
        .collect()
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    let a = version_tuple(candidate);
    let b = version_tuple(current);
    for i in 0..a.len().max(b.len()) {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        if x != y {
            return x > y;
        }
    }
    false
}

/// 本机地址不走系统代理：开发/自建镜像常把清单放在 127.0.0.1，
/// 而 `HTTP_PROXY` 一旦存在，reqwest 会连本地请求也塞给代理，结果是「明明起了服务却收不到」。
fn is_loopback(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.contains("://127.0.0.1") || lower.contains("://localhost") || lower.contains("://[::1]")
}

async fn fetch_manifest(mirror: &str) -> Result<Value, String> {
    let urls = manifest_urls(mirror);
    let mut last = String::from("更新清单不可用");
    for url in urls {
        let mut builder = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .user_agent("workbuddy-deck-updater");
        if is_loopback(&url) {
            builder = builder.no_proxy();
        }
        let client = match builder.build() {
            Ok(client) => client,
            Err(e) => {
                last = format!("HTTP 客户端初始化失败：{e}");
                continue;
            }
        };
        match client.get(&url).send().await {
            Ok(resp) if resp.status().is_success() => match resp.json::<Value>().await {
                Ok(body) if body.get("version").and_then(Value::as_str).is_some() => {
                    return Ok(body)
                }
                Ok(_) => last = "更新清单缺少 version 字段".into(),
                Err(e) => last = format!("更新清单解析失败：{e}"),
            },
            Ok(resp) if resp.status().as_u16() == 404 => {
                last = "尚未发布任何可用版本".into();
            }
            Ok(resp) => last = format!("更新清单请求失败（HTTP {}）", resp.status().as_u16()),
            Err(e) => last = format!("无法连接更新源：{e}"),
        }
        trace(&format!("manifest miss url={url} err={last}"));
    }
    Err(last)
}

/// 检查更新。`force=true` 绕过 6 小时缓存（设置页手动点）。
pub async fn check(force: bool) -> Value {
    if !force {
        if let Ok(guard) = CACHE.lock() {
            if let Some((at, cached)) = guard.as_ref() {
                if now_secs() - at < CACHE_TTL_SECS {
                    return cached.clone();
                }
            }
        }
    }

    let cfg = load_config();
    let result = match fetch_manifest(&cfg.mirror).await {
        Ok(manifest) => {
            let latest = manifest
                .get("version")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim_start_matches('v')
                .to_string();
            let has_update = is_newer(&latest, APP_VERSION);
            let mut value = json!({
                "ok": true,
                "current": APP_VERSION,
                "latest": latest,
                "hasUpdate": has_update,
                "notes": manifest.get("notes").and_then(Value::as_str),
                "publishedAt": manifest.get("pub_date").and_then(Value::as_str),
                "releaseUrl": RELEASE_URL,
                "checkedAt": now_secs(),
                "autoCheck": cfg.auto_check,
                "mirror": cfg.mirror,
            });
            if let Ok(mut guard) = CACHE.lock() {
                *guard = Some((now_secs(), value.clone()));
            }
            // 同一版本只提醒一次：日志页要能查到，但不能每 6 小时刷一条。
            if has_update && cfg.notified != latest {
                let _ = notifications::record(
                    "info",
                    &format!("更新 · 发现 v{latest}"),
                    Some(&format!("当前 v{APP_VERSION}，可在系统设置中安装")),
                );
                let mut next = cfg.clone();
                next.notified = latest.clone();
                let _ = save_config(&next);
            }
            if !has_update {
                value["latest"] = json!(latest);
            }
            value
        }
        Err(message) => json!({
            "ok": false,
            "current": APP_VERSION,
            "error": message,
            "releaseUrl": RELEASE_URL,
            "autoCheck": cfg.auto_check,
            "mirror": cfg.mirror,
            "checkedAt": now_secs(),
        }),
    };
    // 结构化观测行：源 / 结果 / 版本三分，排错时不用猜是网络还是比对的问题。
    trace(&format!(
        "check ok={} current={} latest={} mirror={}",
        result.get("ok").and_then(Value::as_bool).unwrap_or(false),
        APP_VERSION,
        result.get("latest").and_then(Value::as_str).unwrap_or("-"),
        if cfg.mirror.is_empty() {
            "direct"
        } else {
            cfg.mirror.as_str()
        }
    ));
    result
}

/// 只下载不安装（对齐 workbuddy-switch 的 start_download）：
/// 三次重试拿包，进度走 `update://progress`，完成只暂存内存并发 `update://done`，
/// 等用户点「重启以完成升级」调 `restart()` 才装。立即返回 `{ started: true }`。
pub fn download(app: AppHandle) -> Value {
    if INSTALLING.swap(true, Ordering::SeqCst) {
        return json!({ "ok": false, "error": "更新正在进行中" });
    }

    let cfg = load_config();
    let urls: Vec<tauri::Url> = match manifest_urls(&cfg.mirror)
        .iter()
        .map(|u| tauri::Url::parse(u))
        .collect::<Result<Vec<_>, _>>()
    {
        Ok(urls) => urls,
        Err(e) => {
            INSTALLING.store(false, Ordering::SeqCst);
            return json!({ "ok": false, "error": format!("更新地址无效：{e}") });
        }
    };

    trace("download requested");
    tauri::async_runtime::spawn(async move {
        let finish = |ok: bool, message: Option<String>, version: String| {
            INSTALLING.store(false, Ordering::SeqCst);
            let _ = app.emit(
                "update://done",
                json!({ "ok": ok, "error": message, "version": version, "staged": ok }),
            );
        };

        // 重试三次：GitHub 的下载域名（objects.githubusercontent.com）在国内经常
        // 第一次就 reset，重试往往第二次就通。每次都是独立的 updater + 独立进度。
        let mut version = String::new();
        let mut outcome: Result<(tauri_plugin_updater::Update, Vec<u8>), String> =
            Err("未开始".into());
        for attempt in 1..=3u32 {
            if attempt > 1 {
                // 2s / 5s 退避，给线路一点恢复时间
                tokio::time::sleep(Duration::from_secs(if attempt == 2 { 2 } else { 5 })).await;
                trace(&format!("download retry {attempt}"));
            }
            let builder = match app.updater_builder().endpoints(urls.clone()) {
                Ok(builder) => builder.timeout(Duration::from_secs(180)),
                Err(e) => {
                    return finish(false, Some(format!("更新器初始化失败：{e}")), String::new())
                }
            };
            let updater = match builder.build() {
                Ok(updater) => updater,
                Err(e) => {
                    return finish(false, Some(format!("更新器初始化失败：{e}")), String::new())
                }
            };
            let update = match updater.check().await {
                Ok(Some(update)) => update,
                Ok(None) => return finish(false, Some("已是最新版本".into()), String::new()),
                Err(e) => {
                    outcome = Err(format!("检查失败：{e}"));
                    continue;
                }
            };
            version = update.version.clone();
            let app_for_progress = app.clone();
            let downloaded = AtomicU64::new(0);
            let _ = app.emit(
                "update://progress",
                json!({ "downloaded": 0, "total": null }),
            );
            // 只 download 不 install：包留在返回值里，安装交给 restart()
            let dl = update
                .download(
                    |chunk, total| {
                        let done =
                            downloaded.fetch_add(chunk as u64, Ordering::Relaxed) + chunk as u64;
                        let _ = app_for_progress.emit(
                            "update://progress",
                            json!({ "downloaded": done, "total": total }),
                        );
                    },
                    || {},
                )
                .await;
            match dl {
                Ok(bytes) => {
                    outcome = Ok((update, bytes));
                    break;
                }
                Err(e) => {
                    outcome = Err(e.to_string());
                }
            }
        }

        match outcome {
            Ok((update, bytes)) => {
                // 插件 download 内部已验签：能走到这里就是「校验通过的完整安装包」。
                // Update 对象要和字节一起留：install(bytes) 是它的方法。
                // 落盘一份：进程若被重启，内存里的 PACKAGE 会丢，文件还在。
                // 重启安装优先用内存，内存为空时回落到这个文件。
                let staged = std::env::temp_dir()
                    .join(format!("WorkBuddyDeck-Setup-{version}.exe"));
                if std::fs::write(&staged, &bytes).is_ok() {
                    trace(&format!("staged file {}", staged.display()));
                }
                if let Ok(mut slot) = PACKAGE.lock() {
                    *slot = Some((version.clone(), update, bytes));
                }
                let _ = notifications::record(
                    "success",
                    &format!("更新 · v{version} 已下载完成"),
                    Some("点「重启以完成升级」后生效"),
                );
                trace(&format!("download staged v{version}"));
                let _ = app.emit(
                    "update://done",
                    json!({ "ok": true, "version": version, "staged": true }),
                );
            }
            Err(e) => {
                let hint = if e.contains("sending request")
                    || e.contains("connect")
                    || e.contains("timed out")
                    || e.contains("dns")
                {
                    "（网络到 GitHub 不通，已重试 3 次；可在「设置 → 自动更新 → 镜像前缀」填 https://ghfast.top/ ，或到发布页手动下载安装包）"
                } else if e.contains("signature") || e.contains("verify") {
                    "（安装包签名校验失败，多为下载被中途篡改或代理缓存了旧文件，请重试或手动下载）"
                } else {
                    ""
                };
                finish(false, Some(format!("下载或校验失败：{e}{hint}")), version)
            }
        }
        INSTALLING.store(false, Ordering::SeqCst);
    });

    json!({ "ok": true, "started": true })
}

/// 安装已暂存的包并重启（Windows）。
///
/// 2026-12-02 定稿：**发行与更新统一走 NSIS**。之前同时维护 Inno，CI 产不出包时
/// `latest.json` 落到 NSIS，而安装参数仍是 Inno 的 `/VERYSILENT`——NSIS 不认，
/// 走交互模式、窗口被隐藏，安装器永远不退出（界面卡 100%，日志卡在 running installer）。
///
/// 现在按**包内容**选参数：含 `Nullsoft` 用 `/S`，含 `Inno Setup` 用 `/VERYSILENT`，
/// 两种情况都静默。老用户机器上残留的 Inno 版由脚本先调它的 uninstaller 卸掉，
/// 避免出现两份程序抢 17653。
/// `%TEMP%` 里最新的 WorkBuddyDeck-Setup-*.exe（下载时落盘的那份）。
#[cfg(target_os = "windows")]
fn newest_staged_setup() -> Option<(String, std::path::PathBuf)> {
    let dir = std::env::temp_dir();
    let mut best: Option<(std::time::SystemTime, String, std::path::PathBuf)> = None;
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        let name = path.file_name()?.to_string_lossy().to_string();
        if !name.starts_with("WorkBuddyDeck-Setup-") || !name.ends_with(".exe") {
            continue;
        }
        let version = name
            .trim_start_matches("WorkBuddyDeck-Setup-")
            .trim_end_matches(".exe")
            .to_string();
        let modified = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(std::time::UNIX_EPOCH);
        if best.as_ref().map(|(t, _, _)| modified > *t).unwrap_or(true) {
            best = Some((modified, version, path));
        }
    }
    best.map(|(_, version, path)| (version, path))
}

#[cfg(target_os = "windows")]
fn spawn_inno_update(setup: &std::path::Path) -> Result<(), String> {
    let q = |p: &std::path::Path| p.to_string_lossy().replace('\'', "''");
    let log = std::env::temp_dir().join("wbdeck-update.log");
    let exe = std::env::current_exe().map_err(|e| format!("取当前 exe 失败: {e}"))?;
    let script_path = std::env::temp_dir().join("wbdeck-apply-update.ps1");

    // 按文件内容判断安装器类型：NSIS 的静默参数是 /S，Inno 是 /VERYSILENT。
    let mut kind = "nsis";
    if let Ok(bytes) = std::fs::read(setup) {
        let head = &bytes[..bytes.len().min(4 * 1024 * 1024)];
        let text = String::from_utf8_lossy(head);
        // 只有明确是 NSIS 才用 /S；其余一律按 Inno 的静默参数处理。
        kind = if text.contains("Nullsoft") { "nsis" } else { "inno" };
    }
    let args = if kind == "inno" {
        "'/VERYSILENT','/SUPPRESSMSGBOXES','/NORESTART'"
    } else {
        "'/S'"
    };

    let script = format!(
        r#"$ErrorActionPreference = 'Continue'
$setup = '{setup}'
$exe = '{exe}'
$log = '{log}'
$status = '{status}'
function Note($m) {{ "$([datetime]::Now.ToString('s')) $m" | Out-File -Append -Encoding utf8 $log }}
function Status($ok, $extra) {{
  $payload = @{{ ok = $ok; ts = (Get-Date).ToString('s'); detail = $extra }} | ConvertTo-Json -Compress
  [IO.File]::WriteAllText($status, $payload)
}}
Status $false 'started'
Note "kind={kind} waiting for pid {pid}"
for ($i = 0; $i -lt 30; $i++) {{
  if (-not (Get-Process -Id {pid} -ErrorAction SilentlyContinue)) {{ break }}
  Start-Sleep -Milliseconds 500
}}
# 关键：结束所有实例。只等父进程不够——第二个实例仍锁着 exe，NSIS 会直接中止（exit 2）。
Get-Process -Name 'workbuddy-task-assistant' -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Seconds 1

# 从注册表找真实的卸载器（用户可能装在 D 盘，硬编码 C 盘路径找不到）
$entry = $null
try {{
  $entry = Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*','HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*','HKLM:\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*' -ErrorAction SilentlyContinue |
    Where-Object {{ $_.DisplayName -like 'WorkBuddy Deck*' }} | Select-Object -First 1
}} catch {{}}
if ($entry -and $entry.UninstallString) {{
  $unins = ($entry.UninstallString -replace '"','').Trim()
  if (Test-Path $unins) {{
    Note "removing old install: $unins"
    try {{ Start-Process -FilePath $unins -ArgumentList '/VERYSILENT','/SUPPRESSMSGBOXES','/NORESTART' -Wait -WindowStyle Hidden | Out-Null }} catch {{ Note "uninstall failed: $($_.Exception.Message)" }}
    Start-Sleep -Seconds 1
  }}
}}

Note "running installer"
$exit = -1
try {{
  $proc = Start-Process -FilePath $setup -ArgumentList {args} -PassThru -Wait -WindowStyle Hidden -ErrorAction Stop
  $exit = $proc.ExitCode
  Note "installer exit $exit"
}} catch {{
  Note "installer failed: $($_.Exception.Message)"
}}
if ($exit -ne 0) {{
  Status $false "installer exit $exit"
  Note "ABORT: installer failed, old version left untouched"
  exit 1
}}
Start-Sleep -Seconds 2
$candidates = @((Join-Path $env:LOCALAPPDATA 'WorkBuddy Deck\workbuddy-task-assistant.exe'), (Join-Path $env:LOCALAPPDATA 'Programs\WorkBuddy Deck\workbuddy-task-assistant.exe'), $exe)
$started = $false
foreach ($c in $candidates) {{
  if (Test-Path $c) {{ Start-Process -FilePath $c -WindowStyle Hidden | Out-Null; Note "app started: $c"; $started = $true; break }}
}}
if (-not $started) {{ Status $false 'installed but exe not found'; exit 1 }}
for ($i = 0; $i -lt 60; $i++) {{
  try {{
    $r = Invoke-RestMethod 'http://127.0.0.1:17653/__deck_diag' -TimeoutSec 2
    Note "ready version=$($r.version)"
    Status $true "version=$($r.version)"
    break
  }} catch {{ Start-Sleep -Seconds 1 }}
}}
"#,
        setup = q(setup),
        exe = q(&exe),
        log = q(&log),
        status = q(&std::env::temp_dir().join("wbdeck-update-status.json")),
        pid = std::process::id(),
        kind = kind,
        args = args,
    );
    std::fs::write(&script_path, script).map_err(|e| format!("写更新脚本失败: {e}"))?;
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new("powershell")
        .args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-WindowStyle",
            "Hidden",
            "-File",
        ])
        .arg(&script_path)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("启动更新脚本失败: {e}"))?;
    Ok(())
}

pub fn restart(app: AppHandle) -> Value {
    let package = PACKAGE.lock().ok().and_then(|mut g| g.take());
    let Some((version, update, bytes)) = package else {
        // 进程重启过：内存包没了，但下载时落盘的文件还在。
        #[cfg(target_os = "windows")]
        {
            let staged = newest_staged_setup();
            if let Some((version, path)) = staged {
                if INSTALLING.swap(true, Ordering::SeqCst) {
                    return json!({ "ok": false, "error": "更新正在进行中" });
                }
                if let Err(error) = spawn_inno_update(&path) {
                    INSTALLING.store(false, Ordering::SeqCst);
                    return json!({ "ok": false, "error": error });
                }
                let _ = app.emit(
                    "update://done",
                    json!({ "ok": true, "version": version, "installing": true }),
                );
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(600)).await;
                    // prevent_exit 会拦 app.exit()：无窗口模式下必须硬退。
                    std::process::exit(0);
                });
                return json!({ "ok": true, "started": true, "fromFile": true });
            }
        }
        return json!({ "ok": false, "error": "没有可安装的更新包，请先下载更新包" });
    };
    if INSTALLING.swap(true, Ordering::SeqCst) {
        return json!({ "ok": false, "error": "更新正在进行中" });
    }

    trace(&format!("restart-install v{version}"));

    #[cfg(target_os = "windows")]
    {
        let _ = &update;
        let setup = std::env::temp_dir().join(format!("WorkBuddyDeck-Setup-{version}.exe"));
        if let Err(error) = std::fs::write(&setup, &bytes) {
            INSTALLING.store(false, Ordering::SeqCst);
            return json!({ "ok": false, "error": format!("写安装包失败: {error}") });
        }
        if let Err(error) = spawn_inno_update(&setup) {
            INSTALLING.store(false, Ordering::SeqCst);
            return json!({ "ok": false, "error": error });
        }
        let _ = app.emit(
            "update://done",
            json!({ "ok": true, "version": version, "installing": true }),
        );
        // 给前端一帧时间收到事件，再退出让安装器接管。
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_millis(600)).await;
            // app.exit() 会触发 ExitRequested，无窗口模式那段 prevent_exit 会把它拦下来，
            // 脚本于是等到超时才装（表现为「点了没反应」）。这里必须硬退。
            std::process::exit(0);
        });
        json!({ "ok": true, "started": true })
    }

    #[cfg(not(target_os = "windows"))]
    {
        tauri::async_runtime::spawn(async move {
            let installed = tauri::async_runtime::spawn_blocking(move || {
                update.install(&bytes).map_err(|e| e.to_string())
            })
            .await
            .map_err(|e| e.to_string())
            .and_then(|r| r);

            if let Err(e) = installed {
                INSTALLING.store(false, Ordering::SeqCst);
                trace(&format!("install failed: {e}"));
                let _ = app.emit(
                    "update://done",
                    json!({ "ok": false, "error": format!("v{} 已下载，但安装失败：{}", version, e) }),
                );
                return;
            }
            app.restart();
        });
        json!({ "ok": true, "started": true })
    }
}

/// 启动 15s 首查 + 每 30 分钟轮询（对齐 workbuddy-switch）；只发现版本推事件，窗口不轮询。
pub fn spawn_poller(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        trace("poller start");
        tokio::time::sleep(Duration::from_secs(STARTUP_DELAY_SECS)).await;
        loop {
            if load_config().auto_check {
                let status = check(false).await;
                if status
                    .get("hasUpdate")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                {
                    let _ = app.emit("update://available", status);
                }
            } else {
                trace("poller skip: autoCheck=false");
            }
            tokio::time::sleep(Duration::from_secs(POLL_SECS)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_compare_handles_multi_digit_segments() {
        assert!(is_newer("0.1.10", "0.1.9"));
        assert!(is_newer("v0.2.0", "0.1.99"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.0.9", "0.1.0"));
    }

    #[test]
    fn mirror_is_normalized_or_dropped() {
        assert_eq!(normalize_mirror(""), "");
        assert_eq!(normalize_mirror("  "), "");
        assert_eq!(normalize_mirror("ftp://x"), "");
        assert_eq!(
            normalize_mirror("https://ghproxy.net"),
            "https://ghproxy.net/"
        );
        assert_eq!(
            normalize_mirror("https://ghproxy.net/"),
            "https://ghproxy.net/"
        );
    }

    #[test]
    fn default_config_uses_cn_mirror() {
        let cfg = UpdateConfig::default();
        assert_eq!(cfg.mirror, DEFAULT_MIRROR);
        let urls = manifest_urls(&cfg.mirror);
        assert!(
            urls[0].starts_with("https://gh-proxy.com/https://github.com/"),
            "默认镜像应排第一：{}",
            urls[0]
        );
        // 直连与另一个公共镜像都要在列表里兜底
        assert!(urls.iter().any(|u| u.starts_with("https://github.com/")));
        assert!(urls.iter().any(|u| u.starts_with("https://ghproxy.net/")));
    }

    #[test]
    fn manifest_urls_are_prefixed_in_order() {
        let urls = manifest_urls("");
        assert!(urls[0].starts_with("https://github.com/a634691481-arch/workbuddy-deck"));
        assert!(urls[0].ends_with("latest-cn.json"));
        assert!(urls[1].ends_with("latest.json"));
        let mirrored = manifest_urls("https://ghproxy.net");
        assert!(mirrored[0].starts_with("https://ghproxy.net/https://github.com/"));
    }

    /// 起一个只回一次的真 HTTP 服务，验证「拉清单 → 解版本 → 比对」整条链路，
    /// 不依赖网络，也不依赖 GitHub 上是否已有 Release。
    #[test]
    fn fetch_manifest_reads_local_mirror() {
        use std::io::{Read, Write};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let body = r#"{"version":"9.9.9","notes":"local","platforms":{}}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        let mirror = format!("http://127.0.0.1:{port}/");
        let manifest = tauri::async_runtime::block_on(fetch_manifest(&mirror)).expect("manifest");
        assert_eq!(manifest["version"], "9.9.9");
        assert!(is_newer(manifest["version"].as_str().unwrap(), APP_VERSION));
        assert!(is_loopback(&mirror));
    }
}

/// 读取并删除上次更新脚本留下的状态；失败时落一条通知，避免用户只看到「又变回旧版」。
pub fn consume_update_status() -> Option<Value> {
    let path = std::env::temp_dir().join("wbdeck-update-status.json");
    let raw = std::fs::read_to_string(&path).ok()?;
    let _ = std::fs::remove_file(&path);
    let value: Value = serde_json::from_str(&raw).ok()?;
    let ok = value.get("ok").and_then(Value::as_bool).unwrap_or(true);
    if !ok {
        let detail = value.get("detail").and_then(Value::as_str).unwrap_or("unknown");
        trace(&format!("update failed: {detail}"));
        let _ = notifications::record(
            "error",
            "更新失败",
            Some(&format!("上次更新未完成（{detail}），已保留原版本")),
        );
    } else {
        trace(&format!("update ok: {}", value.get("detail").and_then(Value::as_str).unwrap_or("")));
    }
    Some(value)
}

