# Clash Verge Rev Windows 客户端 GPUI 重构方案

**当前交付范围为独立 Windows 版。** [启动、构建与功能范围](../desktop/README.md)以独立版说明为准。0.3.0 的 GPUI 界面包含首页、代理、订阅、连接、规则、日志、测试和设置八个页面。网络选项集中在设置页。安装目录、数据目录、命名管道、Windows 服务和 Mihomo 进程均与原版分开。随包数据支持离线加载 `GEOIP`、`GEOSITE` 和 `IP-ASN` 规则。局域网共享、系统代理、PAC、TUN 及服务模式由用户主动启用。本仓库独立发布 GPUI 版，保留原版客户端源码。原版升级和数据迁移属于后续目标。

**目标是交付仅面向 Windows 的 Rust + GPUI 客户端。** 保留 Mihomo、Windows 服务和已有的 Rust 业务规则，替换桌面界面、进程内通信、系统集成和打包更新。迁移期保留两个独立构建入口，共用一份应用逻辑。正式切换后，Windows 客户端的生产构建和安装包均不依赖 Tauri、Wry、WebView2、React、TypeScript 或 Vite。

首个可操作版本只做一条完整路径。用户能从代理页或托盘切换节点，另一处随即显示内核实际选择，关闭窗口后代理继续工作，重新打开仍能看见正确状态。这个版本同时验证本地通信、写入顺序、托盘和后台生命周期。

| 决策 | 建议 |
| --- | --- |
| 系统和架构 | 独立版仅支持 Windows x64 和 x86。默认构建 x64，32 位 Windows 使用 x86 包。 |
| 首轮投入 | 用 2 周验证 Direct3D、中文输入、托盘后台、命名管道与打包链。原型使用隔离数据和测试内核。 |
| 正式替换条件 | 八个主页面、后台功能、安装更新、旧数据兼容及回退均通过对应 Windows 架构的验收。 |
| 兼容边界 | 保留配置格式、订阅脚本、服务协议、内核和外部面板入口。原生主题承接颜色、字体等设置。任意 CSS 注入需单独确认产品取舍。 |
| 排期假设 | 3 名全职工程师分别负责 Rust 应用层、GPUI、Windows 集成与发布，另有测试支持。预计第 5～7 周交付首个可操作版本，第 18～28 周具备正式替换条件。首轮验证后重估，未计入完整 CSS 兼容。 |

## 1. 现有工程边界

以下基线来自仓库中的 [2.6.1 桌面包](../src-tauri/Cargo.toml)。

| 范围 | 已有实现 | 迁移处理 |
| --- | --- | --- |
| Rust 工作区 | [根清单](../Cargo.toml) 中有 16 个 `clash-verge-*` 库和 1 个本地 Tauri 系统信息插件，另有桌面应用 | 复用 Windows 路径涉及的 15 个库。拆出系统信息、权限判断和诊断生成，导出到剪贴板由桌面层完成。 |
| 桌面入口 | [main.rs](../src-tauri/src/main.rs) 已创建 Tokio 运行时。[lib.rs](../src-tauri/src/lib.rs) 负责单实例、插件和窗口事件。[Handle](../src-tauri/src/core/notify/handle.rs) 经全局 `APP_HANDLE` 取得 Mihomo 和通知能力 | 让两个入口分别装配相同用例。应用层不保存框架句柄。 |
| 页面与状态 | [8 个页面](../src/pages/_navigation.tsx)、[共享状态](../src/store)、[查询缓存](../src/services/query-client.ts)、[写入队列](../src/services/mutate.ts) 和 [事件总线](../src/services/bus) | 视图、交互和局部状态用 GPUI 重写。影响系统或内核的行为归入应用层。 |
| 客户端契约 | [94 条注册命令](../src-tauri/src/ipc.rs)，含 3 条系统信息命令。[事件表](../src-tauri/src/core/notify/notification.rs) 定义 11 个业务事件，[通知表](../src-tauri/src/core/notify/mod.rs) 定义 33 个状态码 | 命令按业务归并为类型化 Rust 方法，详见附录。旧入口存续期间继续生成原契约。 |
| 其他数据通路 | [基础配置与规则](../src/providers/app-data-provider.tsx)、[测速](../src/services/delay.ts)、[提供者更新](../src/hooks/use-provider-updates.ts)、[连接流](../src/hooks/use-connection-data.ts) 等直接使用前端 Mihomo 插件 | 单独覆盖请求、写入和 WebSocket。只迁移注册命令会漏掉这些能力。 |

## 2. 目标架构

```mermaid
flowchart TB
    G["GPUI 主窗口、托盘、快捷键"] --> A["Rust 应用层 · 按用例调用"]
    T["迁移期 Tauri 命令适配器"] -.-> A
    A --> D["现有领域库 · 配置、订阅、策略、视图"]
    A --> L["CoreManager · RunStateStore"]
    A --> P["Windows 适配 · 文件、通知、窗口、更新"]
    L --> S["Windows Service IPC 或受管 Sidecar"]
    S --> M["Mihomo 进程"]
    A --> C["Mihomo 客户端 · 请求与事件流"]
    C -->|"Windows 命名管道"| M
```

图中两条入口代表不同构建产物。启动、停止和切换内核由 `CoreManager` 调度，运行模式与服务健康状态由 [RunStateStore](../src-tauri/src/core/runstate/mod.rs) 管理。Mihomo 客户端只与当前内核通信。桌面层根据应用层返回的结果和快照更新界面。

### 代码归属

| 建议位置 | 职责与依赖 |
| --- | --- |
| `desktop/app/` · `clash-verge-app` | 新增普通 Rust 库。按功能迁入现有 `config`、`enhance`、`feat`、`core` 中的状态、用例和后台任务。组合领域库、服务客户端、文件及网络适配器。禁止依赖 Tauri、GPUI 或具体窗口。 |
| `desktop/windows/` · `clash-verge-gpui` | 新增 Windows 可执行包。拥有 GPUI 事件循环、页面、窗口、托盘、系统菜单和需要主线程的适配器。向应用层提供所需的系统操作。 |
| `src-tauri/` · `clash-verge` | 过渡期保留原发布入口。迁过的功能仅保留参数转换、错误映射、事件投递及旧插件适配。禁止共享库反向引用该入口。 |
| `crates/` | 保持现有领域边界。`proxy-view` 计算代理视图，`dns-policy` 决定 DNS 确认，`draft` 管理草稿，`task` 管理可替换任务。新客户端不得复制这些规则。 |

按[工作区约束](../crates/AGENTS.md)，`crates/` 内的库若需依赖其他工作区成员，唯一允许的目标是 `clash-verge-logging`，因此组合多个库的应用包放在 `desktop/`。两个新包都加入根工作区并继承 lint。平台接口按调用方需要定义，单个操作优先用函数，共享状态的多项操作再定义 trait。首版把 Mihomo 适配器作为应用层模块，避免为每个目录新增一个包。

### 线程、状态和错误

- **主线程**运行 GPUI 事件循环。页面用 `Entity<T>` 保存筛选、焦点、选择和编辑草稿。进入页面时订阅所需状态，离开时释放任务和订阅。后台结果通过前台任务更新仍存活的实体，按需调用 `cx.notify()`。[实体与数据流](https://gpui.rs/docs/concepts/entities/) · [异步任务](https://gpui.rs/docs/concepts/async/)
- **应用运行时**沿用现有 Tokio 的生命周期和并发配置，把 [AsyncHandler](../src-tauri/src/process/async_handler.rs) 对 `tauri::async_runtime` 的依赖换成注入的运行时句柄。网络、文件、进程和定时器在后台执行。主线程不等待阻塞式调用，后台不持有 GPUI 窗口或实体。会话终止保留独立限时清理路径。
- **线程间通信**使用 Rust 类型。GPUI 通过应用入口提交请求，Tokio 用 `oneshot` 返回单次结果，用 `watch` 发布最新状态。日志通过有界队列分批送达。窗口销毁后丢弃界面回调，关键错误由应用层保留到下次读取。
- **读取**按资源发布带版本的只读快照。运行状态、系统代理失败、Sidecar 故障分别沿用原有状态源。先订阅再获取初值，按内核代次、订阅 UID 和请求序号拒绝迟到结果。窗口重建后可重读尚未解决的故障。
- **写入**由页面、托盘和快捷键共用同一用例。相同资源的写入有序执行，每次操作单独返回结果。`busy`、失败、成功分别处理。仅对已有明确合并语义的请求合并，例如[切换订阅](../src/services/profiles.ts)时保留最后一个尚未执行的目标。已提交的外部操作由应用层完成或核对实际状态，关窗只取消界面等待。
- **配置事务**沿用 [effects](../src-tauri/src/feat/effects.rs) 和 [executor](../src-tauri/src/feat/executor.rs) 的字段归类、执行顺序及提交后任务。按需依次取得配置写入、配置更新、内核生命周期和 DNS 的控制权。可回滚数据在持久化并提交后再发布。发生部分失败时保留已经生效的操作、独立提交、通知和错误。

### Mihomo 与系统服务

当前 [Rust 入口](../src-tauri/Cargo.toml)和[前端](../package.json)都依赖 Mihomo 插件。先用锁定版本的请求、响应和失败样本定义兼容测试。在应用层提供无 Tauri 依赖的客户端，优先复用可独立构建的协议实现，缺少的部分按实际调用面补齐。迁移期允许旧入口使用原插件适配，但同一次请求只有一个执行者。

1. 根据[运行模式](../src-tauri/src/core/manager/state.rs)选用 [Service 或 Sidecar 的命名管道](../src-tauri/src/utils/dirs.rs)。保留[用户 SID 与管道权限](../src-tauri/src/core/owner_identity.rs)，用 [Tokio 的命名管道客户端](https://docs.rs/tokio/latest/tokio/net/windows/named_pipe/)作为底层字节流，在其上完成 HTTP 请求和 WebSocket 握手。切换内核时先终止旧会话，更新端点，确认新内核就绪，再恢复订阅。内部通信不要求用户打开外部控制器。
2. 独立版的[服务管理](../desktop/app/src/service/mod.rs)只使用 `ClashVergeGPUIService` 和 `\\.\pipe\clash-verge-gpui-service-v1`。服务归属由固定安装路径、服务账户和用户 SID 确认。控制管道断开后，服务停止本次会话的内核。[本地内核](../desktop/app/src/core.rs)和托管内核都使用 Windows Job Object，启动时持续读取标准输出和错误流，执行就绪探测、终止等待和代次检查。
3. 流量、内存、连接计数、连接明细、分级日志分别按需订阅。同一内核、相同参数共享数据源。首页仅需要数量时使用计数流。窗口隐藏时暂停无消费者的绘制和订阅，托盘、订阅更新、备份计划和代理守卫独立运行。
4. 速率和内存可合并为最新采样。连接先按 ID 计算增量和已关闭记录，再节流绘制。沿用[连接页](../src/hooks/use-connection-data.ts) 500 ms 更新间隔和最多 500 条已关闭记录、[日志页](../src/hooks/use-log-data.ts) 50 ms 批处理和 1,000 条上限作为初始基线。命令结果和未处理错误不能被采样覆盖。

## 3. Windows 桌面实现

采用 `gpui` 与 `gpui_platform` 的配套版本，使用 Win32、Direct3D 11 和 DirectWrite。构建机安装 MSVC 与 Windows SDK，首轮即编译 Release 以验证 `fxc.exe` 和着色器。用仓库[锁定的 Rust 工具链](../rust-toolchain.toml)验证选定依赖，提交匹配的锁文件，使用 `cargo tree -d` 排查重复的 GPUI 类型。[Windows 构建要求](https://gpui.rs/docs/platforms/windows/) · [GPUI 版本规则](https://gpui.rs/docs/reference/versioning/)

建议用工程已有的 `windows` 和 `windows-sys` 绑定封装托盘和全局快捷键。应用存活期间保留一个隐藏的 Win32 顶层窗口接收系统消息，主界面可以独立销毁。先验证 GPUI 消息循环在没有可见窗口时仍能分发这些消息。仅消息窗口收不到广播，无法独自承担 Explorer 重启后的托盘恢复。[窗口类型](https://learn.microsoft.com/en-us/windows/win32/winmsg/window-features) · [任务栏重建通知](https://learn.microsoft.com/en-us/windows/win32/shell/taskbar)

| 场景 | Windows 实现和验收条件 |
| --- | --- |
| 启动和唤醒 | 保留[数据目录归属检查](../src-tauri/src/core/owner_identity.rs)、[单实例锁及本地转发](../src-tauri/src/utils/server.rs)。普通启动、静默启动、再次打开、`clash://` 和 `clash-verge://` 都走同一实例。冷启动期间收到的订阅链接只导入一次。 |
| 关闭和轻量模式 | 用 [`QuitMode::Explicit`](https://docs.rs/gpui/latest/gpui/enum.QuitMode.html) 控制退出。点关闭隐藏窗口，进入轻量模式释放页面、图表和订阅。保留可配置的托盘左键动作，托盘菜单和再次启动均可唤回主窗口。托盘初始化失败时保留可操作的窗口。 |
| 托盘和快捷键 | [Shell_NotifyIcon](https://learn.microsoft.com/en-us/windows/win32/shell/notification-area) 维护图标，系统菜单复用[现有托盘行为](../src-tauri/src/core/tray/mod.rs)。处理 `TaskbarCreated` 后重建图标。[RegisterHotKey](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-registerhotkey) 处理全局组合键，应用内快捷键用 GPUI Action。注册冲突需可见，修改或退出后释放旧注册。 |
| 系统代理和 PAC | 独立版由[代理控制器](../desktop/app/src/network/proxy.rs)负责 Windows 当前用户的局域网代理、本地 PAC、绕过列表、原设置备份及异常退出恢复。内核就绪后才接管。切换前先释放旧设置，释放时核对当前值。 |
| 服务、TUN 和 DNS | [网络控制层](../desktop/app/src/network/mod.rs)检查权限和客户端冲突。启动配置始终关闭 TUN，确认网卡名、协议栈和权限后才允许激活。DNS 选择按配置保存。服务只运行校验过的独立内核。 |
| 开机启动和工具 | 复用 [schtasks](../src-tauri/src/utils/schtasks.rs) 的用户归属、权限和受限的 HKCU Run 回退条件。保留 [UWP 回环工具](../src-tauri/src/core/win_uwp.rs)、启动脚本、系统通知、剪贴板、文件选择及浏览器打开外部面板。 |
| 退出、重启和注销 | 用户主动退出或重启走统一清理。按现有顺序停守卫、清代理、停内核，成功后关闭单实例服务并退出。系统发出 [WM_QUERYENDSESSION](https://learn.microsoft.com/en-us/windows/win32/shutdown/wm-queryendsession) 时及时响应，仅在 [WM_ENDSESSION](https://learn.microsoft.com/en-us/windows/win32/shutdown/wm-endsession) 确认结束后执行有硬超时的清理，取消注销时保持运行。 |

**退出失败需要明确约定。** 当前 [restart_app](../src-tauri/src/feat/clash.rs) 在内核停止失败时会返回，而 [quit](../src-tauri/src/feat/window.rs) 在清理后仍调用退出。建议 GPUI 版在用户主动退出或重启失败时保留托盘和窗口，显示失败原因并允许重试。系统强制结束会话维持限时清理。该差异应在切换前单独验收。

## 4. 页面和交互

保留原有导航、启动页及配置含义。首版沿用左侧导航和右侧内容区。通用输入框、表单、菜单、弹窗、虚拟表格和编辑器用 [GPUI Kit 的 gpui-component](https://github.com/longbridge/gpui-kit) 实现原型。选用与 GPUI 版本一致的组件组合。节点卡片、代理链、流量曲线和运行状态由项目实现。每个页面都覆盖加载中、空数据、内核离线及操作失败。

| 页面 | 迁移范围 | 重点验收 |
| --- | --- | --- |
| 代理 | 代理组、节点、延迟、提供者、固定与取消固定、链式代理 | 同名节点按来源区分。提供者不可用时仍展示可用组。快速选择后首页、代理页与托盘一致。 |
| 首页 | 运行模式、系统代理、TUN、当前节点、IP、流量与内存、卡片布局 | 状态由实际结果驱动。只读信息加载失败时仍可打开设置和修复服务。 |
| 订阅 | 导入、拖拽、排序、定时更新、切换、Merge、Script、可视化节点与规则编辑 | 订阅切换繁忙或失败后重新读取实际选中项。仅成功后执行对应的刷新和断连。 |
| 连接 | 数量、明细、历史、筛选、排序、列配置、单条和全部关闭 | 使用稳定连接 ID 和虚拟表格，滚动或排序后仍关闭正确的连接。 |
| 规则 | 规则列表、搜索、规则提供者和更新 | 更新完成后刷新运行时数据，过期回复不能覆盖新订阅。 |
| 日志 | 快照、实时流、级别、搜索、复制、清空 | 历史快照迟到时保留实时记录。切换级别或清空后旧缓冲不能回填。 |
| 解锁检测 | 复用 `clash-verge-media-unlock`，支持单项和批量检测 | 单项超时不影响其他结果。切换节点后标识旧结果，避免误报当前状态。 |
| 设置 | 服务、内核、端口、DNS、TUN、代理/PAC、Tailscale、更新、备份、外观、语言和快捷键 | 对照 [IVerge](../src-tauri/src/config/verge.rs) 的 Windows 字段验收，重启后核对持久化状态与真实系统状态。 |

### 三项需要提前验证的兼容性

- **原生编辑器应覆盖配置编辑的常用操作。** 现有 [Monaco](../src/services/monaco.ts) 提供 YAML Schema 校验、补全和 PAC 类型提示。用原生编辑控件验证中文组合输入、撤销、查找替换、大文件和错误定位。将 Schema 资源固定到构建输入，分别验收 YAML 补全、JavaScript 和 PAC 提示。保存前仍走 Rust 校验，订阅脚本沿用 [Boa](../crates/clash-verge-profile-script/Cargo.toml)。缺失项进入发布差异表，禁止通过内嵌 WebView 补齐。
- **主题和翻译沿用现有配置。** 映射 `theme_setting` 的颜色、字体和独立的 `theme_mode`，保留 `css_injection` 原文供导出和回退。建议原生版停止执行[任意 CSS](../src/pages/_layout/hooks/use-custom-theme.ts)，改用可配置的颜色、字号、间距和圆角。归并 [15 套前端词条](../src/locales)与 [Rust 语言资源](../crates/clash-verge-i18n)，保留语言别名、中文回退、插值和从右到左布局测试。
- **显示和输入须在 Windows 实机验证。** 沿用[默认 940 × 700、最小 520 × 520 的窗口尺寸](../src-tauri/src/utils/resolve/window.rs)。在 100%、125%、150%、200% 缩放及不同 DPI 双屏间检查窗口坐标、菜单、输入法候选框、长节点名和键盘焦点。验证远程桌面、集成显卡、休眠唤醒与显卡不可用的路径。渲染初始化失败时，提供 Win32 错误提示和退出入口，避免在无可操作界面的情况下接管系统代理。

## 5. 里程碑与交付

时间为团队日历周。每阶段以可运行的 Windows 程序和验收结果为准。独立版仅限本地开发。上游产品贡献遵循[仓库协作规则](../AGENTS.md)。

| 阶段 | 周数 | 交付内容 | 通过条件 |
| --- | ---: | --- | --- |
| M0 可行性 | 2 | x64 和 x86 Release 构建、测试管道、原生编辑器和最小 NSIS 包 | 无 WebView2 的测试环境能启动，中文输入正常，关窗后能从托盘唤回，能经命名管道读取快照和接收实时数据。验收未通过的架构暂缓发布。 |
| M1 切换节点 | 3～5 | 共享应用包、基础窗口、受管测试 Sidecar、代理组列表、节点选择和托盘 | 同一次点击只产生一次预期写入。托盘、窗口及内核一致，重连、快速切换和写盘失败均有可验证结果。 |
| M2 系统接管 | 3～5 | 首页、运行模式、Windows 服务、系统代理、PAC、TUN、DNS、启动和退出 | 测试机覆盖普通用户、管理员、服务已装或缺失、拒绝提权、内核异常退出与服务恢复。无重复内核或指向已停内核的残留代理。 |
| M3 日常功能 | 4～6 | 订阅、编辑器、代理链编辑、规则、连接、日志、解锁、流量图 | 现有订阅能导入、编辑、校验和切换。八页可用，连续切页与断流重连后订阅数回到预期值。 |
| M4 完整候选版 | 4～6 | 剩余设置、主题和语言、自动备份、WebDAV、诊断、快捷键、签名安装包和更新器 | 完成命令与插件功能对照。普通版、固定 WebView2 版均能升级到同一原生版。x64 和 x86 分别验收。 |
| M5 正式切换 | 2～4 | 小范围试用、性能对照、回退演练、切换 Windows 发布任务 | 签名更新和降级恢复通过，网络及数据无阻断问题。回退窗口结束后移除 Windows 旧入口及专用构建任务。 |

### 第一阶段的三个并行交付物

| 负责人 | 两周内可演示的结果 | 失败时的处理 |
| --- | --- | --- |
| GPUI | 同一窗口展示可搜索代理组、虚拟连接表和 YAML 编辑器。测中文输入、粘贴、选区、撤销和缩放。 | 控件未达到输入或编辑要求时，先替换单个控件并重估编辑器工作量。 |
| Rust 应用层 | 用脱敏固定数据校验 `ProxyViewV1`，再经测试命名管道验证版本、代理、提供者及流量订阅。断开重连时旧响应不能污染新会话。 | 内核通信或视图语义未通过前，暂停迁移写操作。 |
| Windows 集成 | 在隔离环境安装、启动、隐藏、释放窗口、从托盘唤回。Explorer 重启后恢复托盘，热键冲突可报告，验证卸载。 | 无窗口状态下消息丢失时，先解决消息分发和退出路径，暂停接管系统网络。 |

### 首个可操作版本的代码边界

1. 将 [`get_proxy_view`](../src-tauri/src/cmd/proxy.rs) 的数据组装移入共享用例。复用 [`selectable_proxies`](../src-tauri/src/feat/proxy_chain.rs)、[`load_proxy_view`](../src-tauri/src/feat/proxy_view.rs) 和 [`clash-verge-proxy-view`](../crates/clash-verge-proxy-view)。保留提供者查询失败时的降级行为。两个入口对同一份数据得到一致的组顺序、来源与选中项。
2. 把[前端选择意图](../src/hooks/use-proxy-selection.ts)和[托盘选择入口](../src-tauri/src/core/tray/mod.rs)接到同一 [`switch_proxy_node`](../src-tauri/src/feat/profile.rs) 用例。保留取消固定、父组联动、链式代理、旧连接清理与锁顺序。每个请求携带目标订阅及内核代次，执行前核验，避免对同名的新组误操作。
3. 用户先点 B 再点 C，界面依次完成请求。若 B 的旧查询最后返回，界面仍显示内核确认的 C。若内核拒绝 C，显示实际选项和失败原因。若内核已切到 C 但记录选择失败，保留 C 并记录保存失败，禁止再发一次切换。

## 6. 数据、安装和回退

### 用户数据

- **正式版沿用原数据目录。** 保留 [APP_ID 与目录解析](../src-tauri/src/utils/dirs.rs)、`config.yaml`、`verge.yaml`、`profiles.yaml`、`profiles/`、图标、备份、已有加密材料及迁移标记。保留缺省字段和旧配置的读取语义。从源配置重新生成 `clash-verge.yaml`。在回退窗口内保持旧版可读，新增原生 UI 偏好单独存放。
- **由过渡版转交 WebView 偏好和草稿。** 建议在最后一个 Tauri 版本从 `localStorage` 导出指定项目，例如[连接表列设置](../src/components/connection/connection-table.tsx)、代理组选择和[未提交的代理链草稿](../src/components/proxy/proxy-groups-chain.tsx)。按用户、订阅和版本导入一次，保留草稿状态。跳过过渡版时使用默认布局并说明可恢复范围，保留旧数据。临时检测结果和缓存可重建。
- **预览版与日常环境隔离。** 使用独立数据目录、单实例记录、管道、端口和测试内核，默认禁用真实系统代理、TUN、启动脚本、开机启动及自动更新。现有 `.dev` 目录仍可能连接已安装服务，完整接管测试放在独立 Windows 虚拟机或专用测试机。生产升级时新旧客户端共用同一套单实例和执行权约束。

### Windows 分发

1. **安装包沿用 [NSIS 按机器安装](../src-tauri/tauri.windows.conf.json)。** 将[现有模板](../src-tauri/packages/windows/installer.nsi)中的 Tauri 模板变量、辅助宏和 `nsis_tauri_utils` 调用替换为独立安装逻辑。正式版保留 `clash-verge.exe` 文件名、安装目录、卸载项、快捷方式、协议注册和用户身份启动。去掉 WebView2 下载及固定运行时打包。
2. **安装器保留现有服务状态。** 从[预构建任务](../scripts/build/prebuild.mjs)提取按架构下载资源、生成清单及计算内核摘要的逻辑。安装包包含 `verge-mihomo.exe`、服务与安装/卸载工具、`enableLoopback.exe` 及所需资源。以实际打包的内核文件生成 `core-hashes.nsh`。升级前记录服务是否存在、启动类型和运行状态，升级后恢复，避免把未安装服务的用户切到服务模式。
3. **兼容两种旧版升级入口。** 保留[普通版](../scripts/release/updater.mjs)和[固定运行时版](../scripts/release/updater-fixed-webview2.mjs)的更新清单入口。相同架构均可指向经签名的原生安装包。保留旧客户端所需的版本、平台键、下载 URL 及签名内容。每种旧包各跑一次真实升级。[Tauri 更新协议](https://v2.tauri.app/plugin/updater/)
4. **原生更新器独立于 Tauri。** 复用[更新器](../src-tauri/src/core/updater.rs)的版本比较、镜像切换、缓存复验、取消、进度、安装互斥和安装语言逻辑。沿用现有签名信任关系，校验通过后才启动安装。分别验证应用更新、内核更新及中途取消。候选版必须完成一次“原生版升级到下一原生版”。
5. **按架构分批发布并支持回退。** 先发独立预览包，再向自愿试用的用户提供升级，最后切换稳定清单。出现数据损坏、服务接管冲突、残留系统代理、无法启动或更新验签异常时，立即停止该架构分发。已升级用户使用预先演练的签名恢复包，版本需满足当前更新器比较规则。仅撤回清单不能恢复已安装版本。

首次正式写入前在当前用户目录创建可恢复的配置快照。回退前先退出 GPUI、释放执行权并保留最新数据。优先由旧版读取兼容文件，只有在读取失败且用户确认时才从快照恢复，防止丢掉升级后的订阅修改。回退验收包含服务状态、单实例、代理/PAC、TUN、订阅、备份、深链和开机启动。

## 7. 验收与构建

| 验收层级 | 证据和建议门槛 |
| --- | --- |
| 业务一致性 | 使用相同脱敏订阅、Merge、Script、DNS 和代理数据，对照两版的运行配置、代理组、模式、通知和错误。只允许明确列出的时间、路径等环境差异。校验失败时原配置可恢复。 |
| 状态和交互 | 应用层测试覆盖并发写入、过期快照、服务切换和部分失败。[GPUI 测试](https://gpui.rs/docs/concepts/testing/)覆盖点击、键盘焦点、页面切换和实体释放。真实 Windows 验证输入法、托盘、UAC、注销和网络状态。 |
| 长时间运行 | 同一场景连续隐藏与唤回 100 次，切换代理组、连接和日志页。每轮结束时后台任务、管道连接、窗口及句柄回到稳定范围。连续运行 8 小时，检查崩溃、订阅重复和内存持续增长。 |
| 发布完整性 | 在干净 Windows 环境做全新安装、覆盖安装、签名错误拒绝、下载中断、升级回退及卸载。实际应用依赖树无 Tauri 和 Wry，安装清单无 WebView2，启动和编辑配置无需浏览器运行时。 |

**性能指标为建议目标，尚无实测收益。** 在同一台 Windows 设备上使用相同架构、Release 优化级别、内核版本、配置、显示缩放和本地回放数据。分别报告客户端进程树总开销及独立的 Mihomo、Service 开销。旧版计入所属 WebView2 子进程。两版均记录 GPU 显存，并将独立统计的内核和服务排除在客户端合计之外。只比较工作量和渲染可见性相同的样本。

- 冷启动各测 30 次，记录进程启动到窗口首次可交互、内核可用两个时间点的中位数和 P95。建议两项 P95 均不超过旧版的 110%。
- 在 60 Hz 屏幕回放 2,000 个节点、10,000 条活动连接和每秒 500 条日志，按场景分别测量。建议滚动帧时长 P95 不高于 20 ms，输入到界面反馈 P95 不高于 100 ms。网络完成时间单独记录。
- 首页空闲、托盘常驻、轻量模式各稳定 5 分钟后采样 10 分钟。对比进程树私有提交量、CPU 和 GPU 占用。建议常驻 CPU 与内存不高于旧版，任一明显回退须定位后再切换。

### 构建任务

把两个新包加入 [Rust 检查范围](../scripts/checks/rust.mjs)和 [Cargo Make 任务](../makefiles/rust.toml)，单独覆盖 `desktop/app/` 与 `desktop/windows/`。旧版仍消费共享类型时，同步更新[契约输入](../scripts/contract/inputs.json)及[契约检查](../.github/workflows/contract-parity.yml)，保留 `cargo make contract-check`、`pnpm typecheck` 和受影响的前端测试。生成文件继续由生成器维护。

Windows x64 和 x86 分别使用 `x86_64-pc-windows-msvc` 和 `i686-pc-windows-msvc` 构建。

```powershell
cargo make crate-boundaries
cargo make rust-validate
cargo test --locked -p clash-verge-app -p clash-verge-gpui
cargo clippy --locked -p clash-verge-app -p clash-verge-gpui --all-targets -- -D warnings
pwsh -NoProfile -File .\scripts\build\gpui.ps1 -Architecture x64
pwsh -NoProfile -File .\scripts\build\gpui.ps1 -Architecture x86
```

完成切换后，Windows 生产任务直接构建 Rust 可执行文件、准备资源并调用 NSIS。原生应用版本由 Cargo 清单提供，更新清单读取同一版本。移除 Windows 生产链中的 `tauri-build`、Tauri 插件、TS 契约生成、前端打包和固定 WebView2 变体。保留旧安装包的升级入口与已验证的恢复包。

## 附录 · Windows 命令迁移对照

按 [`collect_commands!`](../src-tauri/src/ipc.rs) 注册项计数，共 94 项。表中保留旧名称用于验收。同组命令可以共用一个用例或状态源，GPUI 客户端无需复刻原 IPC 层。

| 功能 | 交付阶段 | 项数 | 旧命令 |
| --- | --- | ---: | --- |
| 节点与代理链 | M1，编辑能力在 M3 | 4 | `get_proxy_view`、`set_proxy_chain`、`switch_proxy_node`、`test_delay` |
| 内核运行与故障 | M1～M2 | 6 | `restart_core`、`take_core_fallback_notice`、`get_runtime_state`、`get_pending_failures`、`get_sidecar_failure`、`get_core_startup_error` |
| 服务与回退 | M2 | 9 | `install_service`、`uninstall_service`、`reinstall_service`、`repair_service`、`continue_with_sidecar`、`sync_runtime_providers`、`take_service_fallback_notice`、`take_service_repair_notice`、`take_service_owner_notice` |
| 代理、端口与网卡 | M2 | 9 | `probe_listener`、`save_proxy_ports`、`get_sys_proxy`、`get_auto_proxy`、`get_embedded_server_port`、`get_network_interfaces`、`tailscale_route_conflicts`、`get_system_hostname`、`get_network_interfaces_info` |
| 配置与运行模式 | M2～M3 | 10 | `get_clash_info`、`patch_clash_config`、`patch_clash_mode`、`get_clash_mode`、`get_runtime_config`、`get_runtime_yaml`、`get_runtime_logs`、`take_discarded_keys_notice`、`get_verge_config`、`patch_verge_config` |
| DNS 覆盖 | M2 | 6 | `save_dns_config`、`apply_dns_config`、`set_dns_override`、`take_dns_override_notice`、`get_dns_config_content`、`validate_dns_config` |
| 订阅及文件 | M3 | 13 | `get_profiles`、`enhance_profiles`、`patch_profiles_config`、`view_profile`、`patch_profile`、`create_profile`、`import_profile`、`reorder_profile`、`update_profile`、`delete_profile`、`read_profile_file`、`save_profile_file`、`get_next_update_time` |
| 日志与解锁 | M3 | 4 | `get_clash_logs`、`get_unlock_items`、`check_media_unlock`、`check_media_unlock_item` |
| 本地备份与 WebDAV | M4 | 11 | `create_local_backup`、`list_local_backup`、`delete_local_backup`、`restore_local_backup`、`import_local_backup`、`export_local_backup`、`create_webdav_backup`、`save_webdav_config`、`list_webdav_backup`、`delete_webdav_backup`、`restore_webdav_backup` |
| 内核下载和切换 | M4 | 5 | `upgrade_clash_core`、`is_clash_core_installed`、`download_clash_core`、`cancel_clash_core_download`、`change_clash_core` |
| 应用更新 | M4 | 2 | `install_update`、`cancel_update_download` |
| 窗口和进程 | M1～M2 | 3 | `restart_app`、`entry_lightweight_mode`、`exit_app` |
| 系统信息和工具 | M4 | 5 | `get_system_info`、`get_app_uptime`、`export_diagnostic_info`、`invoke_uwp_tool`、`copy_clash_env` |
| 目录与图标 | M4 | 6 | `open_app_dir`、`open_logs_dir`、`open_core_dir`、`get_app_dir`、`copy_icon_file`、`download_icon_cache` |
| WebView 开发工具 | M5 移除 | 1 | `open_devtools` |

另行验收前端插件直连的配置与规则读取、提供者更新、测速、Geo 更新、连接关闭、流量与日志订阅，以及[前端事件总线](../src/services/bus/create-bus-handlers.ts)中的全量测速操作。旧版事件交由 Tauri 适配器转换，GPUI 端直接消费类型化结果、状态快照和操作通知。
