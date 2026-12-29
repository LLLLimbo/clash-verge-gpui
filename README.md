<p align="center">
  <img src="./src-tauri/icons/icon.png" alt="Clash Verge GPUI" width="88" />
</p>

<h1 align="center">Clash Verge GPUI</h1>

<p align="center">
  Windows 原生代理客户端 · Rust + GPUI · Mihomo v1.19.36
</p>

<p align="center">
  <a href="https://github.com/LLLLimbo/clash-verge-gpui/releases/latest">最新发布</a> ·
  <a href="./desktop/README.md">使用手册</a> ·
  <a href="./desktop/README.md#构建与验证">从源码构建</a> ·
  <a href="https://github.com/clash-verge-rev/clash-verge-rev">上游项目</a>
</p>

这是基于 [Clash Verge Rev](https://github.com/clash-verge-rev/clash-verge-rev) 的独立 Windows 版本，由本仓库维护和发布。桌面界面使用 GPUI，无需 WebView2。安装目录、配置文件、内核进程和 Windows 服务均与原版分开。

## 下载 v0.3.0

| Windows 版本 | 安装程序 | ZIP 压缩包 |
| --- | --- | --- |
| **64 位（推荐）** | [下载 x64 安装程序](https://github.com/LLLLimbo/clash-verge-gpui/releases/download/gpui-v0.3.0/Clash-Verge-GPUI-0.3.0-x64-setup.exe) | [下载 x64 ZIP](https://github.com/LLLLimbo/clash-verge-gpui/releases/download/gpui-v0.3.0/Clash-Verge-GPUI-0.3.0-x64.zip) |
| 32 位 | [下载 x86 安装程序](https://github.com/LLLLimbo/clash-verge-gpui/releases/download/gpui-v0.3.0/Clash-Verge-GPUI-0.3.0-x86-setup.exe) | [下载 x86 ZIP](https://github.com/LLLLimbo/clash-verge-gpui/releases/download/gpui-v0.3.0/Clash-Verge-GPUI-0.3.0-x86.zip) |

x64 包使用 amd64-v2 内核。选择 ZIP 时，请完整解压后运行 `clash-verge-gpui.exe`，保留同目录的内核、服务程序和数据文件。

安装程序和应用未进行 Windows 代码签名。可用 PowerShell 的 `Get-FileHash -Algorithm SHA256` 将下载文件的哈希值与 [SHA256SUMS](https://github.com/LLLLimbo/clash-verge-gpui/releases/download/gpui-v0.3.0/SHA256SUMS) 对照。

## 开始使用

1. 打开 **订阅**，在顶部粘贴完整的 HTTPS 订阅链接并按回车，或直接拖入本地 YAML 文件。内置配置只提供直连和拒绝策略。
2. 在 **代理** 中选择策略组和节点。首页显示当前配置、节点、代理模式和实时流量。
3. 需要代理单个应用时，在 **设置 → Clash 设置 → 端口设置** 开启混合端口。需要使用 Windows 系统代理时，前往 **设置 → 系统设置 → 网络设置** 选择手动代理或 PAC。TUN 需要管理员权限或本版的独立服务。

**首次启动不会接管系统网络。** 原版或其内核仍在运行、Windows 已有其他手动代理或 PAC 时，本版会阻止接管。可继续使用单独的本机端口。局域网共享默认关闭，仅建议在可信网络上开启。

| 首页 · 浅色 | 代理组 · 深色 |
| --- | --- |
| ![订阅、当前节点和网络设置](./docs/gpui/home.jpg) | ![代理组和节点选择](./docs/gpui/proxies-dark.jpg) |

以上截图使用示例数据。还可以查看[流量统计](./docs/gpui/traffic-dark.jpg)和[订阅管理](./docs/gpui/profiles.jpg)。

## 功能与限制

- 支持订阅导入与更新、YAML 编辑、策略组切换、节点测速、代理链和托盘操作。
- 可查看活动连接、匹配规则和内核日志，按服务执行解锁测试。
- 支持 Windows 系统代理、PAC、TUN、独立服务、DNS 设置和局域网共享。
- 当前版本暂不支持远程规则集及代理提供者下载、订阅脚本、WebDAV 备份、自动更新和原版数据迁移。详见[使用手册](./desktop/README.md)。

## 构建

在装有 Rust MSVC 工具链、Visual Studio C++ 生成工具和 Windows SDK 的 Windows 电脑上，用 PowerShell 7 在仓库根目录执行以下命令。

```powershell
pwsh -NoProfile -File .\scripts\build\gpui.ps1 -Architecture x64 -Test
```

产物位于 `target\gpui\0.3.0\`。x86 构建所需的组件和可选参数见[构建与验证](./desktop/README.md#构建与验证)。

## 来源与许可

[Clash Verge](https://github.com/zzzgydi/clash-verge) 和 [Clash Verge Rev](https://github.com/clash-verge-rev/clash-verge-rev) 的原有代码、图标和界面设计为本版提供了基础。原版 Tauri 客户端的说明保留在 [dev 分支](https://github.com/LLLLimbo/clash-verge-gpui/blob/dev/README.md)。

本项目采用 [GPL-3.0](./LICENSE)，随包提供未经修改的 [Mihomo v1.19.36](https://github.com/MetaCubeX/mihomo/tree/v1.19.36) 内核。

[内核与地理数据校验值](./desktop/mihomo.json) · [地理数据来源](./desktop/GEODATA.txt) · [图标许可](./desktop/windows/assets/NOTICE.txt)
