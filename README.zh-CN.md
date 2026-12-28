# tabtsc

[English](README.md) | 简体中文

**Windows 上的多标签远程桌面客户端**

用来代替 `mstsc.exe` 的轻量客户端，带标签页和会话列表。用 Rust 和纯 Win32 编写；RDP 部分使用 Windows
自带的 `mstscax.dll` 控件，`mstsc.exe` 用的也是它。

<img src="docs/screenshot.png" alt="tabtsc 的会话列表" width="775">

## 使用

    cargo build --release
    target\release\tabtsc.exe [会话名 ...]     # 会话名可选，启动后直接打开

启动后是会话列表（点 `+` 可以随时回来）。新建会话，然后双击或按 Enter 连接。没有保存密码时，会在连接时询问；
如果选择保存，登录成功后才会存入 Windows 凭据管理器，不会写进 `sessions.toml`。

- **列表：** 直接输入即可搜索（多个词用空格分隔），用上下键选择；右键可以复制会话、清除已保存的密码
- **编辑：** 可以设置 logo、共享哪些本机磁盘（包括之后接入的）、剪贴板、远程声音、桌面体验（自动、低、中、高）
- **标签：** 中键或 × 关闭，双击进出全屏，右键可以重连或换一个密码
- **全屏：** Ctrl+Alt+Enter 进出；鼠标停在屏幕顶端中间会滑出标签栏，可以直接切换会话
- **切换：** Ctrl+Alt+左 和 Ctrl+Alt+右，全屏时同样有效
- **网络断开：** 先由 RDP 控件自己重连；它放弃后，tabtsc 每 3 到 30 秒重试一次，最多 60 次
- **版本与许可证：** 点会话列表右下角的版本号

程序界面只有英文。

## 文件

位于 `%APPDATA%\tabtsc\`；如果 exe 所在目录里有 `sessions.toml`，则改用那个目录（便携模式）：

- `sessions.toml`：会话。可以手工编辑，程序修改时会保留你的注释
- `state.toml`：窗口位置、最近使用的会话、折叠的分组。可以放心删除
- `tabtsc.log`：每次启动重写，不含密码

密码在 控制面板 → 凭据管理器 → Windows 凭据，名称为 `tabtsc:用户名@主机:端口`。密码只保存在这台电脑上，
换电脑后需要重新输入，便携模式也一样。

## 代码

| 文件 | 内容 |
|---|---|
| `main.rs` | 启动、单实例 |
| `about.rs` | 版本、版权与许可证 |
| `app.rs` | 主窗口、标签与连接流程 |
| `home.rs` / `editor.rs` | 会话列表 / 会话编辑窗口 |
| `field.rs` | 输入框与选择框的统一外观 |
| `choose.rs` / `dialog.rs` | 选择 logo 和磁盘的窗口 / 对话框模板 |
| `logos.rs` | 会话 logo |
| `tabbar.rs` | 标签栏的布局、点击判定、绘制 |
| `keys.rs` | 焦点在会话里时的快捷键 |
| `rdp.rs` / `ole.rs` | RDP 控件 / ActiveX 容器与事件 |
| `scroll.rs` | 会话列表的细滚动条 |
| `resize.rs` | 何时调整会话的分辨率 |
| `config.rs` / `state.rs` | 会话配置 / 程序状态 |
| `secret.rs` | 密码的保存与询问 |
| `log.rs` | 日志文件 |

## 许可证与致谢

GPL-3.0。部分处理思路参考了 [1Remote](https://github.com/1Remote/1Remote)，会话 logo（`res/logos.png`）也取自它，
其中一部分做过修改。
