# AGENTS.md — 工程约定（WorkBuddy 任务助手）

> 本文件是**可执行约定**，不是宣传语。新增/修改代码前先读；提交前按第 8 节清单自检。
> 与 `tasks/ux-review.md`（体验）、`tasks/todo.md`（进度）配合使用。

## 0. 分层与依赖方向

```
前端  src/components/ui/*      纯展示原子组件（无业务、无 invoke）
      src/components/*         业务组件（只接 props / emit，不直接调后端）
      src/composables/*.ts     编排层：状态 / 副作用 / 轮询（唯一允许使用 lib/api 的地方）
      src/App.vue              渲染层：只做布局与事件绑定，不直接 invoke
      src/lib/api.ts           IPC 契约（类型 + invoke 封装，唯一出口）
后端  src-tauri/src/commands.rs 薄命令层：参数校验 + 转调，不含业务编排
      src-tauri/src/executor.rs 批量执行器：进度快照 / 取消 / 结果归类
      wb-switch-core            领域能力（账号、签到、成长任务、旅行、令牌）
```

## 0.1 视觉体系与布局（工业遥测风，改前先读）

**风格原型：Tactical Telemetry / CRT（深色），不与 Swiss Print 浅色混用。**

铁律（违反其一整块就不成立）：
1. **圆角默认 0**（`style.css` 全局 `border-radius: var(--app-radius) !important`）；
   用户可在标题栏「圆角」滑块调 0–16px，值由 `lib/prefs.ts` 写 `<html>` 内联变量，持久化 localStorage。
2. **强调色 = `--accent`（默认航空红）**：`--color-hazard/danger/warning` 全部派生自 `--accent`
   （`color-mix` 混合），标题栏「颜色」格子弹窗可换；磷光绿 `--color-success` 只允许出现在 READY 指示器。
   主题（暗/亮）也在 `lib/prefs.ts`：`html.light` 覆盖 `--color-*` 变量，组件零改动。
3. 不用渐变 / 柔光投影 / 半透明玻璃；层次靠 1px 实线分隔。
   **例外**：用户显式开启「外观 → 背景 = 毛玻璃」时，`html.backdrop` 才把 background/panel/card/titlebar
   换成 rgba 半透明（原生 acrylic/vibrancy 在窗口后面）。默认实底，不改设计基线。
   外观偏好全部在 `src/lib/prefs.ts`（主题/字号/圆角/主题色/密度/斑马纹/高对比/描边/扫描线/图表/动效/侧栏/数字/背景），
   标题栏「外观」弹层是唯一入口；`html` 上的 class + 内联变量是唯一生效方式，组件不各写一套。
   四条实现口径：字号 = `#app` 反向尺寸补偿 + `transform: scale`（**不要用 zoom**，会裁掉右下角）；
   斑马纹只作用于挂了 `.wb-zebra` 的行容器；描边强度只调颜色深浅，**不改线宽**（会拆坏 1px 网格）；
   高对比度只提亮 `muted-foreground/faint` 与描边，不动强调色。

   **动效两条约定（2026-11-03）**：
   - **弹框必须有进出动画**：遮罩用 `<Transition name="wb-modal">` 包住，卡片加 `wb-modal-card`
     类（进入 240ms 上浮 14px + 缩放 0.97，关闭 150ms 反向）。新增弹框照抄这对 class，
     不要再出现「硬闪」的 dialog。
   - **列表增删用 `useListAnim()`**（`composables/useListAnim.ts`，AutoAnimate 封装）：
     只挂在「会增删/重排」的**行容器**上（账号卡片流、任务表行、日志行、归档行），
     **不挂表头**（FLIP transform 会和 sticky 打架）、不挂指标卡/分段控件/图表（数值变化它不管）。
     三条护栏已在封装里：动效=关时禁用、调用方传 `enabled` 判定、批量执行中/超 120 行关闭。
   - **列表交错入场用 `useStaggerList()`**（`composables/useStagger.ts`）：行容器加 `:class="stagger.listClass()"`,
     子项按 nth-child 依次淡入上移（18ms 步长、260ms、cubic-bezier(.22,.61,.36,1)）。
     **源要选「原始数据数组」**（rows/items/props.accounts），不要选筛选后的 computed —— 否则搜索/筛选会不停重播。
     重播靠 class 在 `is-replay` 间切换（两个等价 @keyframes 别名）→ 换 animation-name，不重新挂载 DOM
     （挂载会打断 AutoAnimate 的 FLIP）。位移走独立 `translate` 属性，不碰 `transform`。
     表头/粘性行加 `wb-stagger-skip` 排除（sticky + 位移会打架）。已覆盖：账号卡片、任务行、左侧账号列表、
     积分模型排行、TOKEN 模型/项目、日志时间轴、归档行。
4. 数据一律「等宽 + 大写 + 正字距」，中文模式用短词保持同样节奏。
5. 分隔线优先用 `grid gap-px` + 父子异色（skill §8），不逐条写 border。

```
App.vue = 外壳：TitleBar + [AppSidebar | KeepAlive 分区视图]
AppSidebar 148px  编号导航（01 账号 / 02 任务 / 03 积分 / 04 TOKEN / 05 日志 / 06 系统），
                  选中项 = 3px 航空红竖条；底部 READY（磷光绿）+ ACCTS
                  默认分区 = accounts（先有账号才谈任务与统计）
─────────────────────────────────────────────────────────────
01 AccountsView  账号管理（唯一账号入口：登录 / 导入 / 导出都只在这里）
                 卡片流 grid 1/2/3 列 + gap-2.5（真实间距，卡片带 1px 描边）
                 卡内：序号+名称(mask)+档位+徽标（当前账号/建议优先/模型限流**全部内联名称行**，
                       不占额外卡片高度）/ 余额·额度 / 积分包数·更新时刻
                       / 近期到期前 2 条 + 「查看全部 N」弹框（Teleport）/ 备注 / 删除
02 TasksView（原六段布局，状态在 useAssistant 等 composables）
TitleBar    36px  纯黑 + 底部 2px 危险红，右侧 [中|EN] 语言切换 + 窗控
AppToolbar  40px  [账号操作] + 运行状态 / 进度条 + 刷新（账号增删入口已移出本页）
├ AccountList        240–380px 可拖，bg-panel，含序号 01/02 + 方形勾选
│ └ AccountHeader    40px  单元标识 · 签到态 · 连签 · 今日可得 · 签到按钮
│   ├ TelemetryBar   约 56px  6 格读数：账号 / 签到 / 任务 / **积分总额** / 当前号 / 上轮
│   ├ 失败聚合条      仅失败时出现（红色 + 危险条纹）
│   ├ TaskTable      flex-1（页签 32px + 粘性表头 + 行 34px）
│   └ ActionBar      40px  3 动作 + 中断（2026-11-20 去掉「全部/所选」分段按钮：有勾选只跑勾选，没勾选默认跑全部，作用域自动判定）
LogPanel    24px 折叠头 / 展开 144px（默认展开）
StatusBar   24px  ● READY · 最近刷新 · 账号数 · 日志数
03 CreditsView   积分统计：4 指标 → 每日柱+账号余额 → 分类维度（模型/客户端/账号 三态切换）
                 → 积分明细（TAB：账号 / 积分流水，流水按时间·消耗排序并分页）
                 官方用量 available 时优先，unavailable 回退本地快照口径；
                 右侧副卡 = 互补维度（左列是客户端时看模型，其余看客户端）
04 TokensView    TOKEN 统计：8 指标（两行）→ 消耗构成条 → 数据源 → 每日柱+模型
                 → 项目分布+周×时热力 → 5 格效率指标 → TAB（会话 TOP / 调用明细）
05 LogsView      运行日志（i18n 前缀 rl.*，lg.* 归任务页 LogPanel）：四源合一
                 （notifications.json / auto_daily_logs.json / switch_history.json / error.log）
                 4 指标（总/今日/告警/错误）→ 来源分布条 + 24H 分布
                 → [切换源] 台账 4 格（次数/成功/已回滚/已中止 + 均耗）
                 → 来源 TAB + 关键词搜索 → 时间轴表（时间·来源·级别·标题·详情）
                 清空按源，不提供「全部清空」
06 SettingsView  系统设置：应用信息（版本/平台/数据目录+打开）/ 数据规模（行数·体积·存在性）
                 / 显示偏好（脱敏·语言）/ 自动化摘要（开关·时间·上次执行·跳任务面板）
                 / 维护（按源清空日志）
```

**约束**：
- 视图放 `src/views/`，每个视图自闭环（自己取数、自己处理动作），外壳不掺业务。
- 视图间共享的展示状态（账号数 / 运行态）走 `useShell.ts` 模块级 ref，由数据持有方回写。
- 各视图主列表区用 `flex-1 + overflow-y-auto`，其余定高；不要在视图中再造全局横条。
- **不新增全宽横条**：要加信息，先并进 `AppToolbar` 或 `TelemetryBar` 的格子。
- 同一信息只出现一次（签到态在单元条，余额在遥测带，不重复）。
- 浏览器预览可用 hash 直达分区：`#tasks` / `#credits` / `#tokens` / `#accounts` / `#logs` / `#settings`。
- **运行日志四源**：`events_list` 合并通知存档 + 自动日常日志 + **切换历史** + 错误日志（时间倒序，默认 300 条）；
  `events_clear(source)` 只删单源。任务执行结束时由 executor 写一条通知存档，
  保证「跑完 → 日志里能查到」闭环（原来只弹 toast，关掉即失忆）。
  切换源带结构化前后对照（谁→谁 / 复制几条 / 耗时 / 身份校验），是其余三源缺的那层；
  `filter === "switch"` 时另拉 `switch_history_list` 显示台账（总/成功/回滚/中止 + 均耗）。
- **i18n 前缀占用表**：`lg.*` 归任务页 LogPanel（历史），运行日志用 `rl.*`；新增页面前先 grep 前缀。
- 跨分区跳转统一走 `useShell().go(key)`（`nav` ref 由外壳持有）；组件不要自己改 hash。
- **账号页交互（2026-11-05）**：页头第二行是搜索（名称/ID）+ 排序（默认/余额/健康分/到期）+ 计数 + 卡片↔列表视图切换；
  列表视图只给「关键列 + 设当前 + 查看额度」，完整编辑仍在卡片视图。空态是三步行引导（导入/自动化/托盘）。
- **失败项重试**：`runAction(action, onlyIds?)` 支持只跑指定账号；失败聚合条用失败行的 `accountId` 精确重跑，
  不再为了 1 个失败把整批账号重来。
- **Ctrl+K**：`CommandPalette.vue` 只做分区跳转，**不复制切号/刷新等事务逻辑**（那些有确认与回滚，不能有第二份实现）。
- **系统通知**：跑完只在窗口失焦时发（`@tauri-apps/plugin-notification`），前台静默；通知失败不影响主流程。
- **诊断包**：`export_diagnostics` 出单个 txt（版本/平台/账号条数/日志尾部），**不导出 token 与昵称**。
- **窗口记忆**：`tauri-plugin-window-state` 记忆大小与位置；**选中账号**存 `wb-ta/active-account`，重启回到原号。- **账号的增 / 删 / 导入 / 导出只有账号管理页有入口**；其它页只做「带路」，不重复放按钮。
- **只服务国内版（cn）**：`list_accounts` / `account_overview` 一律走 `account::cn_accounts()`，
  本机导入只扫 cn 登录态，`workbuddy_status` 只认 cn，「当前账号」因此最多一条。
  国际版（ai）账号不进列表、不参与统计——它的接口域名与积分口径都不同，混进来只会全盘失败。
  要做国际版必须**另一套 base url 与积分口径**，不是放开一个 filter 就行。
- **账号库来源只有一个**：`~/.wb-switch/accounts.json`。没装过上游 workbuddy-switch 的用户
  这个文件不存在 → 任务面板与账号管理都是空。所以 `import_local_accounts` 会在**账号管理挂载时
  静默跑一次**，把 WorkBuddy 自己的 auth 文件（cn / ai 两档位）里当前登录的账号补进库；
  页头另有「导入本机」手动入口；外壳启动时也跑一次（用户可能直接进任务面板）。
  导入用 `import_local_if_absent`：**库里已有同 uid 就空转**，绝不能用 auth 文件里可能更旧的
  token 覆盖库里已刷新的 token（否则签到/积分一起失效）。
  **只导当前登录态**：auth 文件里的 `accounts[]` 只有资料没有 token，
  其它账号必须走「浏览器登录」重新授权，不要试图凭空造 token。
- 账号卡片数据走 `account_overview`：`refresh=false` 读本地快照（离线秒开），
  `refresh=true` 并发 4 路拉官方资源包；页面先出本地结果再后台补官方，失败不回滚本地。
- **当前 WorkBuddy 账号**：`workbuddy_status` 读 auth 文件（cn/ai 两档位）与账号库按
  uid/email 匹配，返回 `currentAccountIds`；命中卡片红色描边 + 「当前账号」徽标。
- **切换账号 = `switch_workbuddy_account`（2026-11-20 二次改口径）**：**只换认证 + 会话池划归**——
  `switch_account_detailed(..., restart=false, share=false, [], [], replace_sessions=false)`，
  **热切换优先，重启兜底**（2026-11-23 三次改口径，用户定稿：不重启切换，会话保持当前这套）。
  WorkBuddy 侧栏按 `sessions.user_id` / `spaces.user_id` 过滤，切号后 uid 变了就「看不到上下文」。
  定稿语义：**可见上下文永远只有一套，跟着当前账号走**——切换把上一账号名下的会话与空间整体搬进目标账号、
  目标账号原有会话挪进隔离 uid（`__wb_deck_parked__`，不删除）（`session::reassign_session_pool`，事务保证会话+空间一起改挂；
  不复制、不删除、不改内容；划归前有 reassign-preflight 整库备份）。报告在返回值 `sessionReassign`。
  **禁止再传 `replace_sessions=true`**：那会物理删除目标账号的会话（历史上因此丢过 20 条上下文，
  只能靠 `~/.wb-switch/backups/switch-preflight-*` 逐条恢复）。自动切换同样用 false。
  **热切换三步**（commands.rs switch_workbuddy_account）：①restart=false 只写认证+校验；
  ②运行中划归（WAL 短事务 + 5s 忙等）；③CDP reload + `cdp::probe_identity_uid` 探测页面身份
  （**读 URL 的 `accountSnapshot`**，不是 `lastApplied::__identity`——后者是外观状态，切号后仍是旧 uid）。
  新号=完成（约 1–2s）；旧号/探测不了=**重启客户端让新认证生效**后复探，绝不反向划归。
  返回值带 `mode`：hot / hot_restarted / hot_unverified。
  **认证写成功之后禁止回退会话归属**：回退只退一半（认证仍是新账号），界面按新 uid 查库必然为空，
  就是 2026-11-30「切完账号会话/空间全没了」的现场。只能往前修，不能往回退。
  进度经 `switch-progress` 推送，确认弹框「上下文只有一套、划归新账号、优先热切换」。
  **该命令不抛 Err**：失败返回 `{ ok:false, result, stage, identity, rolledBack, error }`，前端必须判 `ok`。
  三态语义：`blocked`（未动认证）/ `rolled_back`（已还原认证）/ `ok`。失败现场留在弹框里。
  划归失败**不阻断切换**：账号已切对，最坏结果是「新账号显示它自己的旧会话」，重试即可补上。

- **自动切换 = 手动切换的完全同步**（2026-11-05 改）：`auto_switch_apply` 走
  `switch_account_detailed(..., replace_sessions=true)`，任务与空间跟着账号走。
  以前用 `false`（只换认证），切过去是空会话，用户误判「任务被删」。
  三道并发闸门（勿删）：① `AUTO_SWITCH_RUNNING` 进程内互斥；② `executor::is_running()`
  批量任务在跑就不切；③ `auto_switch::try_begin_switch` 跨进程占位（`inFlightAt`，10 分钟 TTL，
  成功才写 `lastSwitchAt` 冷却）。三个入口（1s 事件快路径 / 60s 兜底 / 2min 巡检）统一调这一个函数，
  **不许再各写一份切换**——历史上就是这样 16 秒内对同一目标连切两次、会话被替换两遍。
- **自动切换先问用户（2026-11-05；2026-11-07 改后台行为）**：`askBeforeSwitch`（默认开）+
  `notifyWhenBackground`（默认开）+ `countdownSeconds`（0–120，0 = 一直等你点，默认 15）。
  前台：常驻提示条显示「目标 / 原因 / 倒计时」+ [立即切换][取消本轮]，倒计时结束才切；
  后台（失焦或最小化）：**先把主窗口拉到前台**（`commands.rs` 的 `focus_main_window`：
  `unminimize` + `show` + `set_focus`），确认条要让用户第一眼看到，点「立即切换」才走
  `auto_switch_confirm`；**只有拉不回焦点**（系统拒绝抢焦点等）才退回「只发系统通知 + 提示条待确认」。
  **别把拉窗口逻辑删回「只发通知」**——那样限流确认条会藏在任务栏后面，用户根本看不到。
  两个坑：① 倒计时中点心「立即切换」只举 `AUTO_SWITCH_CONFIRM` 旗，不能再起一次
  （会撞自己的名额闸门）；② 0 秒模式用 `awaitingConfirm` 表示，前端不要起 ticker，
  后端最多等 10 分钟，超时按取消处理。
- **自动切换暂停（2026-11-09）**：用户要求先关闭「自动切换账号」。两个调度入口已在 `src-tauri/src/lib.rs`
  注释（`start_rate_limit_watcher` 的 1s/60s 与 `commands::spawn_auto_switch` 的 2min），两处都加了
  `#[allow(dead_code)]` 保留实现；设置页显示「自动切换已停用」且开关禁用。
  手动切换、`auto_switch_apply` 命令本身仍在（手动触发/恢复调试用）。**恢复时两个入口一起取消注释**，
  只恢复一个会变成「1 秒响应但没巡检」或反之的半残状态。
- **切换的硬约束（勿删）**：① 会话替换 `replaced !== true` 时 fail-closed，不写认证；
  ② 写后读磁盘校验 uid，`identity-mismatch` 必须回滚；③ 历史写入失败不得影响切换结果。
- **切换终态事件（勿删）**：`switch_workbuddy_account` 与 `auto_switch_run` 结束时都发
  `switch-finished`；自动切换三个入口（1s/60s/2min）只有 2min 巡检另发 `auto-switch`。
  前端全局提示条（App.vue `switchStage`）只靠 `switch-finished` 关闭——漏发就是「正在切换」永久残留。
- **账号分组与标签（2026-11-06）**：存档在 core `modules/account_groups.rs`
  （`~/.wb-switch/account_groups.json`，与账号库**分离**，上游同步不覆盖）。
  编辑入口只在账号页（备注编辑面板三合一：备注/分组/标签）；任务页「按组勾选」只读；
  勾了「排除自动切换」的组，成员在 core `auto_switch::candidates()` 就被过滤（含 `auto_switch_check`）。
  测试必须用 `*_at(root)` 私有变体，**禁止**直接测公开函数（会写真存档）。
- **异常提醒中心（2026-11-06）**：`src-tauri/src/alerts.rs`，五类信号
  （balance<3天 / health critical / expiring 3·7 天 / switch 24h 失败 / runfail ≥3 条错误通知）。
  账号侧数据来自 `account_overview` 返回前写入的 `alerts_overview_cache.json`——
  **提醒口径 = 界面口径，不另算一套**。指纹去重 + `alerts_state.json`（忽略 7 天静默；
  首次评估只记 seen 不通知）。后台 10 分钟一轮，新提醒发 `alerts://new`，
  前端失焦才弹系统通知（前台只有铃铛角标）。
- **切换前安全检查（2026-11-06）**：`switch_preflight`（`src-tauri/src/preflight.rs`），
  打开确认弹框时拉：源/目标会话数 + 目标将删除清单（前 5 条）+ 备份
  （`~/.wb-switch/backups/switch-preflight-<ts>/`，正文 + manifest 逐文件 sha256）。
  体积护栏：正文 >512MB **不生成半份备份**，结果里 `skipped:reason=size` 让弹框红字警示。
  检查失败不拦切换（`ok:false` 只降级显示），但备份 skipped/失败必须让用户看见。
- **用量预测 = `account_forecast`**（core `modules/forecast.rs`，纯本地、不发请求）：
  卡片余额后跟 `≈2.4 天`，<3 天红、<7 天高亮正文色。三条口径都别改：
  ① 只把**余额下降**算消耗——签到/领奖会让余额上升，那不是负消耗；
  ② 快照间隔 >1 天要**按天归一**，不能把 3 天的量记在最后一天；
  ③ 样本 <3 天返回 `confidence=insufficient` + `daysLeft=null`，UI 显示「样本 1/3 天」，
  **不许猜**。冷启动期用 `lastDelta`（最近两条快照差）顶上，它只要 2 条就能显示。
- **Token 页环比**：近 7 天 vs 前 7 天，基于 `daily` 末尾 14 天；不足 14 天不显示，
  不拿短的比长的。用量上涨按风险着色（hazard 红），不是按股票口径。
- **账号健康分 = core `modules/health.rs`**：`account_overview` 两个分支都会算，
  挂 `row.health = { score, grade, reasons[] }`，卡片名称前一个 1.5px 圆点
  （good 绿 / warn 灰白 / critical 红），hover 看分数与全部原因。
  扣分表：限流 −35、余额为 0 −50、余额 <10% −30、拉取失败 −20、预测 <3 天 −25、
  快到期额度占多数 −10。**原因码由前端翻（`ac.hz*`），后端不返回中文。**
  改扣分标准前先想清楚：剩 5% 只掉到 80 分会被判成 good，等于没报警。
- **打开外部链接 = `open_external(url)`**：设置页「开源地址」用。**只放行 http/https**——
  这个命令接收前端传来的任意字符串，不校验就等于把 `file://`、自定义协议都交给页面。
- **README 默认中文**：`README.md` 是中文版（GitHub 默认展示），英文版在 `README_EN.md`，两文件顶部互链。
  单张分区截图已移除，README 只留 `docs/screenshots/feature-tour.gif` 一段 15s 演示；
  截图源文件仍留在 `docs/screenshots/` 作为素材，不再被文档引用。
- **数据导出 = `export_data` / `export_all_data`**（`src-tauri/src/export.rs`）：
  四份 CSV —— `accounts` / `tokensDaily` / `tokensModels` / `credits`。三条约定：
  ① **后端直接写盘**，CSV 不回传前端（几 MB 过 IPC 没意义），前端只负责 `save`/`open` 拿路径；
  ② **写 UTF-8 BOM**，否则 Excel 双击打开中文乱码；
  ③ 只导出已有数据，**导出不触发官方刷新**（导出是快照动作）。
  字段全是原始数值（不写 `1.2万`），时间统一 `YYYY-MM-DD HH:MM:SS` 本地时区。
- **托盘读数 = `src-tauri/src/tray.rs`**：tooltip 显示「账号数 · 合计余额 · 最紧账号 ≈N 天」，
  启动时刷一次 + 每次 `account_overview` 后刷一次。预测样本不足时显示「预测样本不足」，
  **不编一个天数**。
- **限流自动切换 = core `modules/auto_switch.rs`**（与 `rotate.rs` 分工不同：rotate 按
  「积分到期紧迫度」主动轮换、要拉官方接口；这里按「限流事件」被动响应、**只读本地台账**）：
  每 2 分钟巡检，当前账号被限流 → 切到同档位、未限流、余额 ≥ `minRemaining` 的最富账号。
  **三个安全默认不能改**：`enabled=false`、`notify_only=true`（自动切换会关进程打断用户）、
  冷却 30 分钟。自动执行时的切换是 **plain**（`replace_sessions=false`）——自动流程绝不碰会话数据。
  拿不到当前账号一律 Skip，宁可不动也不能瞎切。
- **自动更新 = `src-tauri/src/update.rs` + `tauri-plugin-updater`**：检查与安装是两条独立路径，
  别合并。检查用 `reqwest` 直读 release 资产 `latest.json`（**不走 GitHub API**：60 次/小时/IP，
  多人共用出口 IP 会集体 403）；安装交给插件做 minisign 校验与 NSIS 覆盖。
  三条不能动的前提：
  ① **版本基线只认本应用 `env!("CARGO_PKG_VERSION")`**，不许再借 core 的 `APP_VERSION`
  （core 是 0.1.62，一比就错，标题栏曾因此硬编码显示 0.1.62）；
  ② 签名校验失败必须中止，不做「先装后补签」；
  ③ **静默更新（2026-11-03 用户改口径；2026-11-08 补可见层）**：检测到新版本直接下载安装并重启，
     **后台执行逻辑仍静默**（不打断、不掐批次）；但安装一开始必须弹 `UpdateDialog`，
     展示版本说明 + 下载进度，阶段依次「下载中 → 启动安装程序 → 重启安装」，
     下载/安装期间不可关闭，只有失败才给关闭按钮。标题栏仍不显示角标。
     唯一让步：`useShell().running` 为真（批量任务在跑）时每 15s 复查，等空闲再装，
     绝不掐断正在跑的批次。同一版本只自动装一次，失败不重试（防坏包把应用卡进重启循环）。
     设置页保留手动「检查 / 下载并安装」兜底，手动安装同样走这个弹框。
     **别把弹框删回「完全无提示」**：用户的诉求是「知道在更新、看得到进度」，不是回到不可见。
  发版闭环：`npm run bump X.Y.Z --tag` → CI 构建签名 → Release → 客户端 8s 首查 / 每 6h 轮询。
  `bundle.createUpdaterArtifacts=true` 意味着**本地打安装包必须带 `TAURI_SIGNING_PRIVATE_KEY`**，
  只想要 exe 时用 `npm run tauri build -- --no-bundle`（不触发签名）。
- **启动动画 = `src/components/BootOverlay.vue`（页面内遮罩，不是独立窗口）**：
  主窗口 `visible:false`，Vue 挂载后前端调 `app_ready` 才显示——此时遮罩已绘制，不会先白后黑。
  遮罩铺满窗口（尺寸天然等于窗口，不会像独立小窗那样装不下不同 DPI 的排版），
  2.45s 起淡出、2.85s 卸载。
  **两个状态别合并**：`loaded`（读数读完 → 显示 synced/ready）与 `leaving`（淡出 + 卸载）。
  混用一个标志位会让遮罩在 1.3s 就消失（已踩过）。
  卸载后主界面直接可交互；浏览器预览同样会播一遍，属预期。
- **额度窗口没有独立模型**（2026-10-30 核实后放弃）：WorkBuddy 官方**不提供** 5h / 7d
  这类窗口字段；积分包到期（含企业配额周期）走 `resources[].expireAt`，限流恢复走
  `rateLimits[].resetAt`，卡片上已分别有到期时间与「28m 后恢复」倒计时。
  再抽一层 `QuotaWindow` 只是把同一批数据换个形状，属于重复建模，别再提。

**硬规则**：依赖只能向下。`ui/*` 不得 import `lib/api`；`components/*` 不得直接 `invoke`；
所有 IPC 只能经由 `composables/*` → `lib/api.ts`，一个关注点一个 composable（`useAssistant` / `useBalance`）。

## 1. 可扩展（Extensibility）

- **新增一种批量动作**：只改三处 —— `executor.rs` 的 `ACTION` 常量与 `classify()` 分支、`commands.rs` 一个薄命令、`App.vue` 的按钮表（数据驱动，不写 if 链）。
- **新增一个展示字段**：加在后端 `summary()`/`detail()` 的 JSON 里，前端类型同步；不新增专用命令。
- **禁止**：为一个页面需求在后端开专用接口；把业务分支写进命令行层。
- 动作/状态用**枚举 + 集中映射**（`Outcome`、`statusOf()`），不用散落的字符串比较。新增状态码时改映射表一处。

## 2. 可维护（Maintainability）

- 单文件 **≤ 300 行**、单函数 **≤ 60 行**；超了就拆（`App.vue` 410 → 160 行，逻辑移入 composable）。
- **SFC 首行必须是 `<script setup lang="ts">`**：整文件覆写时最容易丢，丢了会把 script 当模板解析，
  报 `Attribute name cannot contain U+0022`。改完 `.vue` 先 `head -1` 自查。
- 命名表达意图：`submit()`、`classify()`、`runningLabel`；不用 `data`/`tmp`/`flag`。
- 注释只写**为什么**（约束、坑、反直觉处），不复述代码。每个文件头一句话说明职责。
- 无魔法值：超时、轮询间隔、宽度上下限、日志上限全部提为具名常量。
- **浏览器可预览**：`isTauri()`（`lib/tauri-env.ts`）守卫所有窗口 API，`npx vite --port 1421`
  直接开页面看布局；依赖 IPC 的数据会为空，仅用于排版调试，**不要为此在生产代码里留 mock 数据**。
- 同一概念只有一个名字（"账号"不混用 account/user/acc 于界面文案）。

## 3. 可观测（Observability）

- 后端：关键路径打结构化前缀日志 `[run] action=growth done=3/6 ok=2 fail=1`；**不打印令牌、手机号、邮箱全文**（脱敏为 `138****1234`）。
- 每轮执行记录：动作、账号数、耗时、成功/失败/跳过、取消原因。
- 前端：日志面板就是观测面，必须包含**时间 + 主体 + 结果 + 失败原因**四要素；不写"操作成功"这类无信息量的话。
- 失败必须可追溯：错误串带上「哪个账号 + 哪个阶段 + 服务端原话」。
- 三态齐备：加载（骨架）/ 空（区分"未选账号/无任务/读取失败"）/ 错误（可重试）。

## 4. 质量（Quality）

- 提交前必须全绿：`npm run verify`（= `vue-tsc --noEmit` + `cargo clippy -- -D warnings` + `cargo check`）。
- **零警告**：`cargo clippy -D warnings` 与 `tsc` 不允许遗留 warning。
- 类型不留 `any`；后端返回值一律显式 `interface`，`invoke<T>` 必填泛型。
- 逻辑分支必须有测试或可复现验证步骤；纯函数（`classify`/`statusOf`/`progressOf`）优先单测。
- 不为通过检查而 `#[allow]`/`@ts-ignore`；确需豁免必须写明原因与移除条件。

## 5. 安全（Security）

- **令牌永不出后端**：`summary()`/`detail()` 只回显 label/variant/note，不返回 access_token / refresh_token / uid。
- 日志与异常**禁止**出现令牌、完整手机号、邮箱；统一走脱敏函数。
- 前端不直连官方 API：所有请求经 core，便于统一加超时、重试、鉴权。
- 命令参数必须校验（空 id、未知 action、越界数字），非法输入返回明确 `Err`，不 panic。
- 外部进程仅白名单：`launch_main_app` 只允许启动 `wb-switch-rust.exe`，不接任意路径。
- 破坏性能力（删除会话/清空）默认不引入；必须引入时前端二次确认 + 后端可回滚 + 单独命令。

## 6. 性能（Performance）

- 轮询只在**运行中**开启（400ms），结束立即停表；空闲零请求。
- 列表 > 200 行时启用窗口化；当前账号列表按需渲染即可，但要留好切换点。
- 搜索输入 **debounce 150ms**，不在每次按键触发过滤重算（大数据量时）。
- 避免全量刷新：操作后只刷新受影响的账号；"刷新全部"是显式动作。
- 单账号串行执行（也降低风控风险），不并发打接口。

## 7. 健壮（Robustness）

- 后端：`Result<T, String>` 出口，错误带上下文；不 `unwrap()` 在请求/IO 路径上（`Mutex` 中毒用 `ok()` 兜底）。
- 单账号失败**不中断整轮**；取消标志在每个账号开始前检查，当前账号允许做完一个原子步骤。
- 并发互斥：`RUNNING` 用 `swap(true)` 保证只允许一轮；重复触发返回 `busy` 而不是排队。
- 前端：所有 `invoke` 包 `try/catch`，失败进日志 + toast，不能只 console。
- 状态机明确：`idle → running → done|cancelled`；按钮可用性由状态推导，不靠散落布尔。

## 8. 提交前清单（DoD）

- [ ] `npm run verify` 全绿（tsc 0 错误、clippy 0 警告）
- [ ] 新增动作已在 `classify()` 注册，统计三类计数正确
- [ ] 失败路径手动验证过（断网 / 无效账号 / 取消）
- [ ] 日志四要素齐全，无敏感信息
- [ ] 空/加载/错误三态都在
- [ ] 键盘可完成主流程（选账号 → 执行 → 取消）
- [ ] 无新增 `any` / `unwrap` / 硬编码色值 / 魔法数字
