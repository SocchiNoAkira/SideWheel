# SideWheel

Windows 托盘常驻的鼠标侧键轮盘工具：同时按下鼠标的两个侧键（X1 / X2）呼出轮盘，移动指针选择功能，松开任一侧键执行。

采用 **Rust + 原生 Win32 + Direct2D/DirectWrite** 实现，无 .NET / Electron / WebView2 运行时依赖，空闲私有工作集约 **2.3 MB**，单可执行文件约 **630 KB**。

## 特性

- **双键触发**：150 ms（80–300 ms 可调）时间窗内按下 X1 + X2 呼出轮盘；单按侧键保留浏览器后退/前进等原有功能（短按补发单击、长按补发按下）。
- **1–8 项自定义轮盘**：支持方向选择、中心死区取消、错峰展开 / EaseOutBack 回弹 / 悬停弹簧动画，高 DPI 与多显示器工作区夹紧；轮盘置顶、不抢焦点、点击穿透。
- **39 个内置 Windows 常用功能 + 4 类自定义动作**：快捷键、打开程序/文件/文件夹、打开网址、输入文本。
- **屏蔽触发**：全屏前台应用（按显示器判定，排除最大化窗口与桌面）以及进程名/完整路径黑名单；命中屏蔽时输入完全透传，轮盘打开后切入屏蔽应用立即取消。
- **插件扩展**：声明式扩展包（`plugin.json`，无代码）+ 原生 C ABI DLL 插件（按需加载、执行后卸载）。
- **托盘常驻**：单实例、关闭设置隐藏到托盘、开机自启（HKCU `Run`，无需管理员权限）、原子配置写入与损坏备份、滚动日志。全程本地运行，无网络请求与遥测，不记录按键内容或窗口标题。

## 环境要求

- Windows 10 / 11 x64
- Rust 2024 edition（建议最新稳定版）与 MSVC 工具链（Visual Studio Build Tools / Community）
- 编译二进制无需 Python；仅重新生成图标或示例插件 DLL 时需要 Python 3

## 构建与运行

```powershell
cargo build --release
.\target\release\sidewheel.exe              # 启动并显示设置窗口
.\target\release\sidewheel.exe --autostart  # 仅驻留托盘，不显示窗口
```

生成单文件 `target/release/sidewheel.exe`。将 exe 与 `plugins/` 目录放在同一目录即可使用；插件也可放在 `%APPDATA%\SideWheel\plugins\`。

## 使用说明

| 操作 | 行为 |
|---|---|
| 150 ms 内先后按下两个侧键 | 在光标位置呼出轮盘 |
| 移动指针 | 按 12 点钟方向顺时针选中对应扇区；回到中心取消选中 |
| 松开任意一个侧键 | 执行当前选中项；未选中则取消 |
| `Esc` / 鼠标右键 / 切换前台窗口 | 取消轮盘 |
| 单个轮盘项 | 打开即默认选中，松开任一侧键直接执行 |
| 托盘图标左键 | 打开设置窗口 |
| 托盘右键菜单 | 打开设置、启用/暂停轮盘、开机自启、退出 |

设置窗口共 6 页：**轮盘**、**功能库**、**触发与外观**、**屏蔽规则**、**插件**、**常规**。支持快捷键录制、从运行中的应用或 exe 文件添加屏蔽项、预览轮盘（不实际执行动作）；保存后立即生效。

### 默认轮盘项

复制、粘贴、截图、显示桌面。

### 内置功能（39 项）

- **编辑与剪贴板（10）**：复制、粘贴、剪切、撤销、重做、全选、保存、查找、打印、关闭当前窗口
- **窗口与系统（11）**：切换窗口、显示桌面、锁定电脑、任务管理器、运行、文件资源管理器、系统设置、截图、剪贴板历史、投影、任务视图
- **浏览器与导航（7）**：后退、前进、刷新、新建标签页、关闭标签页、恢复关闭的标签页、聚焦地址栏
- **媒体与音量（6）**：音量加、音量减、静音、播放/暂停、上一曲、下一曲
- **启动与打开（5）**：记事本、计算器、终端、控制面板、回收站

快捷键类动作发送到当前前台应用，实际效果取决于该应用；锁定电脑、截图、打开系统设置等通过系统 API 或 URI 实现。

## 插件

插件目录结构：每个插件占一个子目录，包含 `plugin.json`。原生插件还需同目录的 DLL，并在设置页显式启用。

```
plugins/
  sample.pack/plugin.json      # 声明式扩展包示例
  sample.date/plugin.json      # 原生 DLL 插件清单
```

- **声明式扩展包**：在 `plugin.json` 中声明固定动作（`open`、`url`、`hotkey`、`text` 等），不含可执行代码，无需编译。
- **原生 DLL 插件**：导出 `sw_plugin_api_version()` 与 `sw_plugin_execute(...)`，ABI 定义见 [`sdk/sidewheel_plugin_api.h`](sdk/sidewheel_plugin_api.h)，Rust 示例见 [`plugins-src/sample_date.rs`](plugins-src/sample_date.rs)。宿主在首次执行时才加载 DLL，执行后卸载；启用时记录清单与 DLL 哈希，文件变更后需重新启用。

编译示例原生插件并部署到程序目录：

```powershell
python tools/build_plugins.py
```

## 配置与日志

| 路径 | 说明 |
|---|---|
| `%APPDATA%\SideWheel\config.json` | 主配置（原子写入；损坏时备份为 `config.corrupt-*.json` 并恢复默认） |
| `%LOCALAPPDATA%\SideWheel\logs\sidewheel.log` | 滚动日志，超过 1 MB 转为 `.old` |
| `<程序目录>\plugins\` 或 `%APPDATA%\SideWheel\plugins\` | 插件目录 |

## 项目结构

```
src/
  main.rs          入口与主线程消息循环
  win.rs           全局状态与运行时配置应用
  tray.rs          托盘图标与菜单
  settings.rs      6 页原生 Win32 设置界面
  input_hook.rs    WH_MOUSE_LL 低级鼠标钩子
  chord_fsm.rs     纯双键触发状态机（含单键补发与看门狗逻辑）
  input_shared.rs  钩子/UI/监控线程间的无锁原子快照
  inject.rs        SendInput 补发与快捷键注入
  foreground.rs    前台窗口监控、DWM 全屏检测、黑名单
  wheel.rs         Direct2D 分层轮盘窗口与动画
  wheel_math.rs    几何布局、方向扇区与选择算法
  actions.rs       内置功能目录、自定义动作与执行引擎
  plugins.rs       清单解析、声明式扩展包与 C ABI DLL 宿主
  config.rs        配置模型、归一化与持久化
  autostart.rs     HKCU Run 自启动管理
  single_instance.rs  命名互斥体单实例
  logging.rs       滚动日志
assets/           图标、与应用清单（PerMonitorV2 DPI）
tools/            图标与示例插件构建脚本
sdk/              原生插件 C ABI 头文件
plugins/          示例插件清单
plugins-src/      示例原生插件源码
```

## 已知限制

- 前台程序以管理员权限运行时，普通权限的 SideWheel 无法拦截其输入，需以管理员身份运行；带反作弊的游戏可能阻止钩子或输入注入，此时请勿关闭全屏屏蔽。
- 若鼠标驱动将侧键重映射为键盘按键或其他 HID 功能，系统看不到 X1/X2，软件层无法处理。
- 单侧键补发依赖 `SendInput`，极少数只接受原始硬件输入的程序可能不响应。
- 仅支持 Windows x64 与单个轮盘配置；第一版不提供宏录制、嵌套轮盘或自定义图片图标。

## 许可与致谢

本项目为独立 Rust + Win32 实现。轮盘几何、错峰展开/收起节奏与悬停弹簧手感的设计参考了 [GlacierGlimmer/zmd-charge-plus](https://github.com/GlacierGlimmer/zmd-charge-plus) 与 [KnifeLemon/Filee](https://github.com/KnifeLemon/Filee)（均为 MIT 许可），未复制其源码。详见 [NOTICES.txt](NOTICES.txt)。
