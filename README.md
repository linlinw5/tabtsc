# tabtsc

English | [简体中文](README.zh-CN.md)

**Tabbed Remote Desktop client for Windows**

A lightweight replacement for `mstsc.exe` with tabs and a session list. Written in Rust on plain Win32;
the RDP part is `mstscax.dll`, the control that comes with Windows and that `mstsc.exe` uses too.

<img src="docs/screenshot.png" alt="The session list of tabtsc" width="775">

## Usage

    cargo build --release
    target\release\tabtsc.exe [session name ...]     # optional: sessions to open right away

The program starts with the session list (`+` brings it back). Create a session, then double-click it or
press Enter to connect. If no password is saved, you are asked for it when connecting. If you choose to
save it, it goes to the Windows Credential Manager once the login has succeeded, never into `sessions.toml`.

- **List:** just type to search (separate several words with spaces), select with Up and Down;
  right-click to duplicate a session or forget its password
- **Editor:** logo, which local drives to share (including those connected later), clipboard,
  remote audio, and desktop experience (automatic, low, medium, high)
- **Tabs:** middle-click or × closes, double-click toggles full screen, right-click to reconnect or
  enter another password
- **Full screen:** Ctrl+Alt+Enter enters and leaves; rest the pointer at the middle of the top edge to
  slide out the tab bar and switch sessions
- **Switching:** Ctrl+Alt+Left and Ctrl+Alt+Right, in full screen as well
- **Lost network:** the RDP control tries to reconnect first; after it gives up, tabtsc tries again
  every 3 to 30 seconds, up to 60 times
- **Version and licenses:** click the version number at the bottom right of the session list

## Files

They are in `%APPDATA%\tabtsc\`, or next to the exe if there is a `sessions.toml` (portable mode):

- `sessions.toml`: the sessions. You can edit it by hand; the program keeps your comments
- `state.toml`: window position, recent sessions and collapsed groups. Safe to delete
- `tabtsc.log`: rewritten on every start, contains no passwords

Passwords are in Control Panel → Credential Manager → Windows Credentials, named
`tabtsc:user@host:port`. They stay on this PC: on another one you have to enter them again, in
portable mode too.

## Code

| File | Content |
|---|---|
| `main.rs` | startup, single instance |
| `about.rs` | version, copyright and licenses |
| `app.rs` | main window, tabs and connecting |
| `home.rs` / `editor.rs` | session list / session editor |
| `field.rs` | common look of text boxes and choices |
| `choose.rs` / `dialog.rs` | logo and drive choosers / dialog templates |
| `logos.rs` | session logos |
| `tabbar.rs` | tab bar layout, hit testing, painting |
| `keys.rs` | shortcuts while a session has the focus |
| `rdp.rs` / `ole.rs` | RDP control / ActiveX container and events |
| `scroll.rs` | slim scroll bar of the session list |
| `resize.rs` | when to change the session's resolution |
| `config.rs` / `state.rs` | session settings / program state |
| `secret.rs` | saving and asking for passwords |
| `log.rs` | log file |

## License and credits

GPL-3.0. Some solutions follow [1Remote](https://github.com/1Remote/1Remote), and the session logos
(`res/logos.png`) are taken from it, some of them modified.
