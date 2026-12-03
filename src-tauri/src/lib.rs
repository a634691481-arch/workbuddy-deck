//! 应用入口：窗口、系统托盘、关闭即最小化。
//!
//! 托盘行为（用户明确要求）：
//! - 关闭按钮 / Alt+F4 不退出，只隐藏窗口，程序继续在托盘常驻。
//! - 左键点托盘图标 = 显示窗口；右键弹快捷菜单（签到 / 日常 / 显示 / 退出）。
//! - 真正退出只能通过托盘菜单「退出」，避免误关导致后台任务中断。

mod alerts;
mod commands;
mod deck_http;
mod executor;
mod export;
mod launcher;
mod preflight;
mod purge;
mod scheduler;
mod token_cache;
mod tray;
mod update;
mod vibrancy;

use tauri::{Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent};

/// 是否显示桌面窗口。
///
/// 2026-11-23 用户定稿：**打包版默认就是「启动器 + 注入器」**——双击只拉起
/// WorkBuddy、带调试端口、注入面板，自己不开窗口。面板从客户端右下角图标进。
///
/// 窗口只在三种情况出现：debug 构建（开发）、显式 `--window` / `--ui`、
/// 或托盘菜单「显示主窗口」。`--headless` 在 debug 下也强制无窗口（`npm run deck`）。
fn window_mode() -> bool {
    if std::env::args().any(|arg| arg == "--headless")
        || std::env::var_os("WB_DECK_HEADLESS").is_some()
    {
        return false;
    }
    if std::env::args().any(|arg| arg == "--window" || arg == "--ui") {
        return true;
    }
    cfg!(debug_assertions)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // `--quit`：停掉后台哨兵（无窗口后没有托盘菜单，「退出」只能走命令行或面板）。
    // 同镜像名全部结束，包括正在执行 --quit 的自己。
    if std::env::args().any(|arg| arg == "--quit") {
        #[cfg(windows)]
        {
            let _ = std::process::Command::new("taskkill")
                .args(["/IM", "workbuddy-task-assistant.exe", "/F"])
                .status();
        }
        std::process::exit(0);
    }

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        // 自动更新：签名校验 + NSIS 覆盖安装由插件负责，这里只提供清单与入口
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_notification::init())
        // 窗口位置/大小记忆：默认存在 app config 目录
        .plugin(tauri_plugin_window_state::Builder::default().build())
        .invoke_handler(tauri::generate_handler![
            commands::list_accounts,
            commands::import_local_accounts,
            commands::account_detail,
            commands::account_balance,
            commands::total_balance,
            commands::start_login,
            commands::poll_login,
            commands::checkin_now,
            commands::run_status,
            commands::cancel_run,
            commands::run_checkin,
            commands::run_growth,
            commands::growth_assets,
            commands::run_travel,
            commands::run_daily,
            commands::cdp_status,
            commands::cdp_restart_client,
            commands::launch_main_app,
            commands::export_accounts_file,
            commands::preview_import_file,
            commands::import_accounts_file,
            commands::auto_daily_get,
            commands::auto_daily_set,
            commands::credit_statistics,
            commands::token_statistics,
            commands::account_delete,
            commands::account_set_note,
            commands::account_overview,
            commands::account_forecast,
            commands::workbuddy_status,
            commands::switch_workbuddy_account,
            commands::refresh_all_tokens,
            commands::events_list,
            commands::events_clear,
            commands::switch_history_list,
            commands::system_info,
            commands::open_store_dir,
            commands::open_external,
            commands::open_workbuddy_deeplink,
            commands::export_data,
            commands::export_all_data,
            commands::export_diagnostics,
            commands::auto_switch_status,
            commands::auto_switch_set,
            commands::auto_switch_logs,
            commands::auto_switch_apply,
            commands::auto_switch_confirm,
            commands::auto_switch_pending,
            commands::auto_switch_cancel,
            commands::auto_switch_clear_logs,
            commands::auto_switch_check,
            commands::account_groups_list,
            commands::account_group_save,
            commands::account_group_remove,
            commands::account_member_save,
            commands::alerts_list,
            commands::alerts_dismiss,
            commands::alerts_dismiss_all,
            commands::switch_preflight,
            commands::update_check,
            commands::update_download,
            commands::update_restart,
            commands::update_config_get,
            commands::update_config_set,
            commands::archived_tasks_stats,
            commands::archived_tasks_list,
            commands::purge_archived_tasks,
            commands::app_ready,
            vibrancy::set_backdrop,
        ])
        .setup(|app| {
            // 2026-11-09 用户要求暂时关闭「自动切换账号」：限流快路径/兜底轮询一并停掉。
            // 恢复时把这行取消注释（与 spawn_auto_switch 一起恢复，只恢复一个会变成半残状态）。
            // start_rate_limit_watcher(app.handle().clone());

            let show_window = window_mode();
            if show_window {
                // tauri.conf 里 main 是 `create:false`，窗口一个都不建；开发/--window 时这里补建。
                // visible:false 起步，前端挂载后由 app_ready 显示，避免先白后黑闪一下。
                if app.get_webview_window("main").is_none() {
                    let _ = WebviewWindowBuilder::new(
                        app,
                        "main",
                        WebviewUrl::App("index.html".into()),
                    )
                    .title("WorkBuddy Deck")
                    .inner_size(1360.0, 860.0)
                    .min_inner_size(1100.0, 700.0)
                    .visible(false)
                    .build();
                }
            } else {
                // 打包版形态（对齐 WorkDaddy）：无窗口、无托盘，只有后台哨兵 + 注入。
                // 已有实例占着本地桥时再起一个，WorkBuddy 页面里会长出两个悬浮图标。
                // 先等 800ms 再判：热重启时旧进程刚被杀，端口还在 TIME_WAIT，
                // 一上来就判会把自己判成「已有实例」然后永远起不来。
                if deck_http::already_serving() {
                    std::thread::sleep(std::time::Duration::from_millis(800));
                    if deck_http::already_serving() {
                        // 已有哨兵：让它在客户端被关掉时重新拉起，然后本进程退出。
                        // 之前这里是静默退出——WB 关了以后点图标毫无反应，就是这个原因。
                        let woke = deck_http::wake_existing();
                        eprintln!("[deck] 已有实例在运行，已请求唤醒客户端（{woke}）；本次退出");
                        if !woke {
                            // 旧哨兵无响应（桥挂了）：让它退出，用户再点一次即可全新启动。
                            eprintln!("[deck] 旧实例无响应，已请求结束，下次点击将全新启动");
                            let _ = std::process::Command::new("taskkill")
                                .args(["/IM", "workbuddy-task-assistant.exe", "/F"])
                                .status();
                        }
                        // 直接退进程：走 app.exit() 会被下面 ExitRequested 的拦截挡住。
                        std::process::exit(0);
                    }
                }
                eprintln!("[deck] 后台模式：无窗口、无托盘，启动器 + 注入器；面板在客户端右下角");
            }

            // 启动器前置校验（2026-11-21 打包分发）：官方客户端没装弹窗退出；
            // 运行中提示先关闭；未运行直接带调试端口拉起 —— 之后 widget 守护负责注入。
            launcher::spawn_preflight(app.handle().clone());
            // 上次更新脚本的结果：失败要留痕，不能让用户只看到「版本又变回去了」。
            let _ = update::consume_update_status();


            // 限流巡检：默认关闭，开启后每 2 分钟判定一次
            // 2026-11-09 用户要求暂时关闭「自动切换账号」：先注释调度入口，手动切换不受影响。
            // 恢复时把下面一行取消注释即可（三个入口都挂在这个 spawn 里，不要只恢复其中之一）。
            // commands::spawn_auto_switch(app.handle().clone());

            // 每日定时调度：常驻期间后台自转，到点自动跑「全部日常」
            scheduler::spawn(app.handle().clone());

            // 自动更新轮询 / 异常提醒都靠桌面窗口呈现，无窗口模式下没有窗口可弹，跳过。
            if show_window {
                // 自动更新轮询：启动 8s 后首查，之后每 6 小时（可在设置里关闭）
                update::spawn_poller(app.handle().clone());

                // 异常提醒中心：启动 20s 首评，之后每 10 分钟
                alerts::spawn_poller(app.handle().clone());
            }

            // CDP 悬浮图标守护：WorkBuddy 页面右下角常驻小图标，
            // 点击在**页面内**弹出 Deck 面板（iframe 指向本地桥，对齐 WorkDaddy 形态）。
            // 客户端未开调试端口时守护进程自动带参拉起（冷却 60s），不影响任何功能。
            match deck_http::start(app.handle().clone()) {
                Some(panel_url) => {
                    let url = panel_url.clone();
                    // spawn_widget_daemon 内部用 tokio::spawn，必须在运行时上下文里调用。
                    tauri::async_runtime::spawn(async move {
                        wb_switch_core::modules::cdp::spawn_widget_daemon(url);
                    });
                }
                None => {
                    eprintln!("[deck] 本地桥启动失败，页面内面板不可用（独立窗口不受影响）");
                }
            }

            // 换肤守护：CDP 注入跟着 renderer 存活，WorkBuddy 一重载就没了（方案天性）。
            // 每 15s 查一次 `~/.wb-switch/skin.json`：贴着的主题掉了、或官方把明暗档位
            // 翻回去了，就重贴；客户端没开调试端口时只记状态、不动进程。
            // 打包形态是无窗口的，所以它必须放在 `if show_window` 之外。
            Ok(())
        })
        // 关闭即隐藏：保留后台执行与托盘，不销毁 WebView（下次显示无需重建）
        .on_window_event(|window, event| {
            // 只拦主窗口：启动画面与其它辅助窗口必须能真正关闭，
            // 否则启动窗会一直压在主界面上（曾因这条全局拦截复现）。
            if window.label() != "main" {
                return;
            }
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        // 调试/截图辅助：WB_START_NAV=tasks 等让窗口直达指定分区。
        // 前端监听 hashchange，这里只改 hash，不 reload（幂等比较防重复触发）。
        .on_page_load(|webview, _payload| {
            if let Ok(nav) = std::env::var("WB_START_NAV") {
                let _ = webview.eval(format!(
                    "if (window.location.hash !== '#{n}') window.location.hash = '#{n}';",
                    n = nav
                ));
            }
        })
        .build(tauri::generate_context!())
        .expect("启动 WorkBuddy 任务助手失败")
        .run(|_app, event| {
            // 无窗口模式下窗口在 setup 里就被销毁了，Tauri 默认「最后一个窗口关掉就退出」，
            // 必须显式拦下，否则进程起来 1 秒就自己退了。
            // 有窗口模式不拦：托盘「退出」与 app.exit() 要能真正结束进程。
            if !window_mode() {
                if let tauri::RunEvent::ExitRequested { api, .. } = event {
                    api.prevent_exit();
                }
            }
        });
}

/// 限流实时响应：走 hook 事件文件的 1 秒 stat 快路径，**不扫日志目录**。
///
/// 为什么不用文件系统监听（notify）：日志目录按天分文件夹、活跃期每秒多次写入，
/// 递归监听会持续产生事件与上下文切换，对一台要长期挂机的工具来说不划算。
/// 现有 `rate_limit_events::spawn_watcher` 每秒只做一次 `stat`（没有新字节直接返回），
/// 命中新事件才解析——空闲开销基本为零，延迟 1 秒，足够。
///
/// 60s 兜底轮询保留：hook 未安装时日志扫描路径仍能捞出限流，只是慢一点。
#[allow(dead_code)] // 2026-11-09 自动切换暂停：实现保留，恢复调用即可
fn start_rate_limit_watcher(app: tauri::AppHandle) {
    let app_for_hook = app.clone();
    wb_switch_core::modules::rate_limit_events::spawn_watcher(move || {
        let app = app_for_hook.clone();
        tauri::async_runtime::spawn(async move {
            let payload = commands::auto_switch_apply(app).await;
            if payload.get("action").and_then(|value| value.as_str()) == Some("switch") {
                eprintln!("[rate-watch] {payload}");
            }
        });
    });

    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
            wb_switch_core::modules::limits::invalidate_scan_cache();
            let _ = commands::auto_switch_apply(app.clone()).await;
        }
    });
}
