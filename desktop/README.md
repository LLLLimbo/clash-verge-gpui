# Clash Verge GPUI · Windows 使用手册

[下载 v0.3.0](https://github.com/LLLLimbo/clash-verge-gpui/releases/tag/gpui-v0.3.0) · [项目首页](../README.md)

本版使用 Rust、GPUI 和自带的 Mihomo v1.19.36。旧版 Tauri 客户端可继续运行。两个版本的安装目录、用户数据、单实例信号和控制通道相互独立。

## 启动与退出

Windows x64 可使用 `Clash-Verge-GPUI-0.3.0-x64-setup.exe` 安装，或解压 `Clash-Verge-GPUI-0.3.0-x64.zip` 后启动 `clash-verge-gpui.exe`。请完整解压，保留与主程序同目录的内核、服务辅助程序和四个地理数据库文件。支持 Windows x64 和 x86。x64 包采用 amd64-v2 内核，32 位 Windows 使用 x86 包。安装程序和应用未进行 Windows 代码签名。

首次启动时内核运行，混合端口、局域网连接、系统代理、PAC、TUN、服务模式和启动时恢复均关闭。内置配置只提供直连和拒绝策略。GPUI 版不连接或管理原版的 Windows 服务。

1. 在 **订阅** 页顶部的 **订阅文件链接** 输入框中粘贴完整 HTTPS 地址，保留 `?clash=1` 等查询参数，按回车或点击 **导入**。成功后新配置自动选中。失败时保留当前配置，可修改链接后重试。只有回环地址支持 HTTP 订阅。也可点击右上角的文件夹图标，或将一个本地 `.yaml` 或 `.yml` 文件拖入订阅页。
2. 在 **代理** 页选择策略组和节点。**规则** 模式按规则分流，**全局** 模式使用 GLOBAL 组，**直连** 模式跳过代理选择。窗口和托盘以 Mihomo 确认的选择为准。
3. 只代理指定应用时，在 **设置 → Clash 设置 → 端口设置** 选择一个空闲端口，再把该应用的 HTTP 或 SOCKS5 代理设为 `127.0.0.1` 和所选端口。建议端口为 `17897`，要求 TCP 和 UDP 均可用。
4. 要让手机或其他设备使用此代理，请在 **设置 → Clash 设置 → 局域网连接** 开启共享。有多个地址时，选择与设备同网段的 Wi-Fi 或以太网网卡。确认后，把卡片显示的 IP 地址和端口填入设备的手动代理设置。
5. 需要 Windows 代理、PAC 或虚拟网卡时，打开 **设置 → 系统设置 → 网络设置**。首页也提供系统代理与虚拟网卡的快捷开关。原版 Clash Verge 或其内核仍在运行、Windows 已有其他手动代理或 PAC 时，GPUI 版拒绝接管。可以继续使用单独的本机混合端口。
6. 默认关闭窗口后保留托盘、内核及已启用的网络功能。点击 GPUI 托盘图标或再次启动同一数据目录的程序可以唤回。**设置 → Verge 高级设置 → 退出程序** 和托盘的 **退出** 会释放本实例的代理、关闭本实例的 TUN 并停止托管的内核。

安装程序使用当前用户目录 `%LOCALAPPDATA%\Programs\Clash Verge GPUI`，创建独立的开始菜单快捷方式和卸载项。更新前请从托盘完全退出 GPUI 版。0.1.0 至 0.2.3 的 GPUI 配置可继续使用。普通安装不会注册服务。如果已安装旧版 GPUI 独立服务，请先关闭服务模式，再通过 **网络设置 → 服务模式 → 修复** 更新服务及数据文件。卸载保留用户数据，可选择一并移除本用户安装的独立服务。

## 允许局域网连接

- 可选择一张当前可用的 Wi-Fi 或以太网网卡。仅支持私有 IPv4 地址。共享使用现有混合端口，尚未开启端口时尝试使用 `17897`。本机访问地址仍为 `127.0.0.1`。无需开启系统代理、TUN 或服务模式。
- 共享入口支持 HTTP 和 SOCKS5 的 TCP 连接。客户端通过 [Mihomo 的来源地址限制](https://wiki.metacubex.one/config/general/) 允许所选网段的设备使用代理，不要求密码。请仅在可信网络上开启。订阅中的监听地址、允许范围和额外监听器不会覆盖此设置。
- 在手机的 Wi-Fi 代理设置里选择手动，服务器填写卡片上的 IPv4 地址，端口单独填写。例如卡片显示 `192.168.1.8:17897`，服务器填 `192.168.1.8`，端口填 `17897`。连接不通时检查设备是否同网段、无线网络是否启用客户端隔离，以及 Windows 防火墙是否允许该内核的入站 TCP 连接。客户端不会自动修改防火墙规则。
- 开关共享、切换网卡或修改端口会重启内核并断开现有连接。关闭共享会保留本机混合端口。关闭混合端口、停止内核、退出程序或检测到选中网卡的地址变化时，共享关闭。关闭窗口到托盘时共享继续生效。“启动时恢复”不包含局域网共享。

## 系统代理与虚拟网卡

| 入口 | 行为 |
| --- | --- |
| 网络设置 → 系统代理 → 手动 | 为当前用户设置 [Windows 局域网代理](https://learn.microsoft.com/en-us/windows/win32/api/wininet/ns-wininet-internet_per_conn_optionw)。使用当前混合端口，端口关闭时会先尝试开启 `17897`。仅影响遵循该设置的应用。 |
| 网络设置 → 系统代理 → PAC | 在随机回环端口提供本地自动配置脚本，匹配绕过规则的主机直连，其他主机使用本机 HTTP 代理。 |
| 附加绕过地址 | 用分号分隔主机名、通配符或 IP 地址，例如 `*.example.com;intranet.local;2001:db8::7`。手动代理会自动为 IPv6 地址加方括号，带端口时请写成 `[2001:db8::7]:443`。手动和 PAC 模式均默认绕过本机名、回环地址、常见 IPv4 私网范围和 `*.local`。 |
| 网络设置 → 虚拟网卡 · TUN | 需要服务模式或管理员权限。支持 Mixed、System、gVisor。使用独立网卡 `VergeGPUI`、自动路由、自动识别出口和 TCP/UDP 53 端口的 DNS 劫持。[Mihomo TUN 设置](https://wiki.metacubex.one/config/inbound/tun/) |
| 路由与 MTU | 默认 MTU 为 `1500`，可选范围为 1280 至 9000。可排除至多 64 个 IPv4 或 IPv6 网段，例如 `192.168.0.0/16; fd00::/8`。排除网段仅影响 TUN 路由。严格路由默认关闭，开启后通过临时防火墙规则限制其他网卡的 DNS 请求。[Mihomo 路由设置](https://wiki.metacubex.one/config/inbound/tun/#strict-route) |
| 当前配置的 DNS | 仅在 TUN 开启时生效。默认 Fake IP，服务器为 `223.5.5.5` 和 `1.1.1.1`。可切换到 Redir Host，并填写 1 至 4 个 IPv4 或 IPv6 地址。更新订阅保留本地选择。修改生效中的 DNS 或协议栈会重启内核。[Mihomo DNS 设置](https://wiki.metacubex.one/config/dns/) |
| 启动时恢复 | 默认关闭。开启后尝试恢复上次退出时的系统代理和 TUN，出现冲突时跳过。应用启动不会自动请求提权。 |

切换手动代理与 PAC、变更端口、重启或退出时，程序先比对当前 Windows 设置和 GPUI 版最后写入的值。两者一致时恢复原设置。遇到外部改写则保留外部配置。代理备份保存在数据目录的 `proxy-lease.json`，使用当前用户的 DPAPI 保护。恢复进程在客户端异常退出时检查备份，下一次正常启动也会检查未处理的备份。关闭混合端口会同时停用系统代理。

## 独立 Windows 服务

1. 点击 **设置 → 系统设置 → 服务模式** 右侧的齿轮，选择 **安装并启动**，确认后完成 Windows 管理员授权。服务名为 `ClashVergeGPUIService`，显示名为 `Clash Verge GPUI Service`。服务程序和内核位于当前架构的 Program Files 下的独立目录，服务以 LocalSystem 运行并随系统启动。
2. 状态显示 **已就绪** 后开启 **服务模式**。客户端切换到服务托管的内核，现有连接会断开。此时普通权限客户端可以开启 TUN。仅安装并启动服务不会自动接管系统网络。
3. 关闭服务模式后可停止、启动、修复或卸载独立服务。服务与客户端版本不一致时使用 **修复**。服务根目录、所属用户或账户不匹配时，程序拒绝管理该服务。

客户端通过专用[命名管道](https://learn.microsoft.com/en-us/windows/win32/ipc/named-pipe-security-and-access-rights)请求受限操作，发送配置前比对[管道进程 ID](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-getnamedpipeserverprocessid)和服务管理器返回的进程 ID。服务端使用随包校验的内核，拒绝客户端指定程序或工作目录。桌面会话断开后服务释放该会话的内核，服务本身可保持空闲。托管内核异常中断时客户端尝试回退到未接管系统网络的本地内核。

手动代理和 PAC 已在 x64、x86 独立 WinINet 会话中通过写入与读回验证。当前用户的全局代理切换、跨设备局域网连接、真实网卡路由、管理员授权和服务注册仍需在独立 Windows 测试机上验证。

## 功能范围

| 页面 | 可用功能 |
| --- | --- |
| 首页 | 订阅用量、当前节点与嵌套策略组、网络设置、代理模式、流量统计、网站测试、IP 信息、Clash 与系统信息 |
| 代理 | 代理组折叠与快速定位、代理集合、节点搜索与排序、协议标签、单节点或整组测速、URLTest 固定与恢复自动、代理链 |
| 订阅 | 链接与本地文件导入、新建、拖动排序、切换配置、批量更新与删除、编辑信息、YAML 编辑、查看运行配置、重新激活 |
| 连接 | 活动连接及最近 500 条已关闭连接、TCP 与 UDP 筛选、实时速率、列排序与显隐、连接详情、断开单条或全部连接 |
| 规则 | 按生效顺序查看规则、匹配条件与目标策略，支持搜索 |
| 日志 | 最近 1,000 条内核日志、级别筛选、搜索、切换顺序、暂停、复制和清空 |
| 测试 | 按服务单独检测或批量执行解锁测试，显示结果与地区，支持停止 |
| 设置 | 系统、Clash、Verge 基础与高级设置，支持搜索。包含端口、内核控制、主题、导航栏、节点列数、父组联动、断开旧节点连接和全局快捷键 `Ctrl+Alt+V` |

- **布局** 在侧栏菜单上右键可收起或展开导航栏、解锁菜单排序、恢复默认排序。解锁后拖动菜单项可调整顺序。首页右上角的齿轮可选择显示的卡片。主题可设为浅色、深色或跟随 Windows。
- **网络设置** 在设置页的系统设置分区打开，可调整手动代理与 PAC、局域网共享、网卡、TUN、按配置保存的 DNS、独立服务和启动时恢复等选项。
- **订阅** 输入框遮挡地址。右键订阅卡片可编辑名称、描述或更换地址。更新保留本地节点选择、运行模式和 DNS 偏好，服务器提供用量信息时显示流量和到期时间。删除当前配置前需先切换到其他配置。
- **编辑器** 支持 `Ctrl+F` 查找替换和 `Ctrl+S` 保存并应用。关闭到托盘时，未保存的 YAML 草稿保留在内存中。退出程序前会提示放弃草稿或继续编辑。
- **自动策略** 通过本实例命名管道每 3 秒检查一次[策略组选择](https://github.com/MetaCubeX/mihomo/blob/v1.19.36/hub/route/groups.go#L18-L39)。未固定的自动测速组和故障转移组发生切换时，窗口与托盘更新节点。纯手动组配置会跳过此检查。
- **延迟测试** 可在节点卡片上单独执行。点击代理组的测速图标再点击 **开始** 可测试当前组的搜索结果，测试地址可以更改。最多同时测试 8 项，可取消。测试会向所填目标发送请求。配置内定义的自动测速或健康检查另由 Mihomo 执行。
- **代理链** 支持在可选组中依次选择至少两个配置内定义的节点。断开后可再次选择保存的链。订阅缺失已连接链路中的一跳时，对应链路拒绝连接。应用代理链、配置和端口变动时会重启本实例的内核，已有连接会中断。
- **托盘** 显示至多 40 个可选组，每组列出前 60 个成员。其余成员可从“查看全部节点”进入代理页。
- **流量统计** 点击图表左上角的时间标签，在 1、5、10 分钟间切换。鼠标悬停显示该时刻的上传和下载速度，点击图面可切换平滑曲线与折线。
- **实时数据** 窗口打开时侧栏可显示上传与下载速度和内核内存。打开连接页或日志页时订阅对应数据。关闭窗口后停止采集，连接和日志列表不提供离线历史。
- **网站、IP 和解锁测试** 需要开启混合端口。点击测试或查询后，请求经本实例的混合端口发往相应服务。网站测试使用 Apple、GitHub、Google 和 YouTube，出口 IP 查询使用 `api.ip.sb`。切换节点会清除旧结果。
- **代理组图标** 支持内嵌图标。启用代理组图标且混合端口已开启时，进入代理页可通过本实例加载配置中指定的 HTTPS 图标。隔离模式不下载远程图标。

## 配置与数据

独立数据目录默认为 `%LOCALAPPDATA%\Clash Verge GPUI`。请勿将 `--data-dir` 指向原版的数据目录。Mihomo 的控制接口使用本实例专有的 Windows 命名管道。

`client.json` 中的订阅地址、描述和配置正文通过 [Windows DPAPI](https://learn.microsoft.com/zh-cn/windows/win32/api/dpapi/nf-dpapi-cryptprotectdata) 按当前用户保护。配置名、节点选择、代理链、用量及界面偏好仍是明文。早期 GPUI 预览版的明文字段在下一次成功保存时转换。配置校验和启动内核时，运行配置通过 [Mihomo 标准输入](https://github.com/MetaCubeX/mihomo/blob/v1.19.36/main.go#L151-L187) 传递。请保留原始订阅地址或 YAML，单独复制 `client.json` 到其他账户或电脑可能无法解密。

导入文件为 UTF-8，大小上限为 8 MiB。支持 `proxies`、`proxy-groups`、内联 `proxy-providers`、`rules`、`sub-rules`、`hosts`、`geodata-mode` 和部分内核选项。程序保留配置原文，未启用的顶层字段显示在订阅页的编辑器中。外部监听器、控制器、TUN 和 DNS 等设置不会从订阅直接生效。内核校验失败时不会用无效配置替换原配置。

随包的 `Country.mmdb`、`ASN.mmdb`、`geoip.dat` 和 `geosite.dat` 来自 [MetaCubeX/meta-rules-dat](https://github.com/MetaCubeX/meta-rules-dat)。`GEOIP`、`IP-ASN` 和 `GEOSITE` 规则使用本地数据。程序启动时校验数据目录下 `mihomo` 文件夹中的工作副本，缺失或损坏时从安装目录恢复。服务模式使用独立副本。无需手动删除数据库或复制原版文件。

当前版本尚未提供远程规则集和代理提供者下载、订阅脚本、WebDAV 备份、自动更新或原版数据迁移。服务模式限制涉及本地证书、私钥或配置文件路径的节点参数。

## 命令行

调试构建、`--isolated`、`--data-dir` 或 `--core` 均启用隔离模式。隔离模式下禁用局域网共享、真实系统代理、TUN 和服务管理，已保存的接管偏好不会自动应用。

| 参数 | 行为 |
| --- | --- |
| `--data-dir <目录>` | 使用独立的数据目录。同一路径同时只允许一个实例 |
| `--core <路径>` | 指定本实例要启动的 Mihomo 可执行文件 |
| `--isolated` | 禁用系统网络和服务操作 |
| `--compact` | 使用最小窗口尺寸 520 × 520，默认尺寸 940 × 700 |
| `--background` | 启动到托盘。托盘不可用时显示窗口 |
| `--no-tray` | 禁用托盘，关闭窗口即退出程序 |

## 构建与验证

在仓库根目录使用 PowerShell 7、仓库固定的 Rust 工具链、MSVC C++ 生成工具和 Windows SDK。在 64 位 Windows 上构建 x86 版本时，还需执行 `rustup target add i686-pc-windows-msvc`，并将 NASM 加入 `PATH`。GPUI 构建无需启动前端开发服务器。首次构建需要下载 Cargo 依赖，并用支持 `--retry-all-errors` 的 `curl.exe` 下载带 SHA-256 校验的 Mihomo、地理数据库和 NSIS。

```powershell
pwsh -NoProfile -File .\scripts\build\gpui.ps1 -Test
.\target\gpui\0.3.0\x64\clash-verge-gpui.exe
```

`target\gpui\0.3.0\x64\` 包含主程序、内核、服务辅助程序、地理数据库及许可说明。ZIP、安装程序和 `SHA256SUMS` 位于 `target\gpui\0.3.0\`，工具、地理数据库和内核压缩包缓存在 `target\gpui-cache\`。内核版本、地理数据版本及文件 SHA-256 见 [mihomo.json](mihomo.json)。可以组合使用以下参数。

| 参数 | 行为 |
| --- | --- |
| `-Architecture x64\|x86` | 选择 Windows MSVC 目标，默认 x64。x86 构建需要 NASM |
| `-Test` | 在本机架构上执行测试，再打包 |
| `-TestOnly` | 使用独立测试内核运行测试，跳过发布包构建 |
| `-Offline` | 只使用已缓存的依赖和校验通过的内核、地理数据库与安装工具 |
| `-SkipInstaller` | 只生成可运行目录和 ZIP |

开发调试示例使用专门的数据目录和测试内核。

```powershell
pwsh -NoProfile -File .\scripts\build\gpui.ps1 -TestOnly
cargo run --locked -p clash-verge-gpui -- --no-tray --data-dir target/validation/manual --core target/gpui-cache/test-x64/verge-gpui-core.exe
```

已安装 Cargo Make 时，`cargo make rust-validate --package clash-verge-gpui` 执行格式、编译、Clippy 和测试检查。应用层位于 [app](app/src/lib.rs)，Windows 宿主位于 [windows](windows/src/main.rs)，构建入口为 [gpui.ps1](../scripts/build/gpui.ps1)。长期目标见 [Windows GPUI 重构方案](../docs/GPUI_MIGRATION.md)。
