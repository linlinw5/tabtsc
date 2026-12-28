//! `sessions.toml`: loading, first-run template, and edits that keep the user's comments.

use crate::logos;
use serde::Deserialize;
use std::{
    collections::{BTreeSet, HashSet},
    fs, io,
    path::{Path, PathBuf},
};

const TEMPLATE: &str = r#"# tabtsc sessions. Edit them in the program or here; changes are picked up when you
# switch back to tabtsc. The example below shows all settings; repeat [[session]] for more.

# [[session]]
# name = "Web01"                 # must be unique (or set a unique id as well)
# group = "Production"           # optional, heading in the list
# description = "Front end"      # optional, shown in the list and searched
# logo = "windows"               # optional, picture in the list; the editor shows all names
# host = "192.168.1.10"
# port = 3389                    # optional
# username = 'CORP\admin'        # optional; no escaping needed within single quotes
# redirect_clipboard = true      # optional, default true
# redirect_audio = true          # optional, play the remote sound here, default true
# redirect_drives = false        # optional, true for all or a list: ["C:", "D:", "later"],
#                                # where "later" means drives connected during the session
# experience = "auto"            # optional, or "low", "medium", "high" (wallpaper, animations...)
# grab_keys = true               # optional, send Win, Alt+Tab etc. to the session, default true
# auto_reconnect = true          # optional, after network failures, default true
# auth_level = 2                 # optional, invalid certificate: 0 connect, 1 refuse, 2 ask (default)
#
# Passwords are not kept here: tabtsc asks when connecting and can save them in the
# Windows Credential Manager.
"#;

/// Local drives the session can use.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(try_from = "RawDrives")]
pub enum Drives {
    #[default]
    Off,
    /// Including those connected later.
    All,
    Only { letters: BTreeSet<char>, later: bool },
}

#[derive(Deserialize)]
#[serde(untagged, expecting = "expected true, false or a list like [\"C:\", \"later\"]")]
enum RawDrives {
    Switch(bool),
    List(Vec<String>),
}

impl TryFrom<RawDrives> for Drives {
    type Error = String;

    fn try_from(raw: RawDrives) -> Result<Self, String> {
        let list = match raw {
            RawDrives::Switch(on) => return Ok(if on { Self::All } else { Self::Off }),
            RawDrives::List(l) => l,
        };
        let (mut letters, mut later) = (BTreeSet::new(), false);
        for text in &list {
            let mut c = text.trim().chars();
            match (c.next(), c.as_str()) {
                _ if text.trim().eq_ignore_ascii_case("later") => later = true,
                (Some(l), "" | ":" | ":\\") if l.is_ascii_alphabetic() => {
                    letters.insert(l.to_ascii_uppercase());
                }
                _ => return Err(format!("\"{text}\" is not a drive, write \"C:\" or \"later\"")),
            }
        }
        Ok(Self::only(letters, later))
    }
}

impl Drives {
    pub fn only(letters: impl IntoIterator<Item = char>, later: bool) -> Self {
        let letters: BTreeSet<char> = letters.into_iter().collect();
        if letters.is_empty() && !later { Self::Off } else { Self::Only { letters, later } }
    }

    pub fn includes(&self, letter: char) -> bool {
        match self {
            Self::Off => false,
            Self::All => true,
            Self::Only { letters, .. } => letters.contains(&letter.to_ascii_uppercase()),
        }
    }

    /// Whether drives connected during the session are shared.
    pub fn later(&self) -> bool {
        matches!(self, Self::All | Self::Only { later: true, .. })
    }

    fn names(&self) -> Vec<String> {
        let Self::Only { letters, later } = self else { return Vec::new() };
        letters.iter().map(|c| format!("{c}:")).chain(later.then(|| "later".to_string())).collect()
    }

    pub fn describe(&self) -> String {
        match self {
            Self::Off => "None".into(),
            Self::All => "All".into(),
            Self::Only { .. } => self.names().join(", "),
        }
    }

    fn value(&self) -> toml_edit::Value {
        match self {
            Self::Off => false.into(),
            Self::All => true.into(),
            Self::Only { .. } => self.names().into_iter().collect(),
        }
    }
}

/// What the remote desktop shows, traded for speed. The levels are those of 1Remote.
#[derive(Debug, Clone, Copy, PartialEq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Experience {
    /// Left to the control and the server, which measure the connection.
    #[default]
    Auto,
    Low,
    Medium,
    High,
}

impl Experience {
    /// In the order of the list in the editor.
    pub const ALL: [Self; 4] = [Self::Auto, Self::Low, Self::Medium, Self::High];

    fn name(self) -> &'static str {
        ["auto", "low", "medium", "high"][self as usize]
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Session {
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub description: String,
    /// One of [`logos::NAMES`]; others show the default.
    #[serde(default = "default_logo")]
    pub logo: String,
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default)]
    pub username: String,
    #[serde(default = "yes")]
    pub redirect_clipboard: bool,
    /// Plays the remote sound here; otherwise it is not played at all.
    #[serde(default = "yes")]
    pub redirect_audio: bool,
    #[serde(default)]
    pub redirect_drives: Drives,
    #[serde(default)]
    pub experience: Experience,
    #[serde(default = "yes")]
    pub grab_keys: bool,
    /// Connect again after the network failed; the control's own attempts come first.
    #[serde(default = "yes")]
    pub auto_reconnect: bool,
    #[serde(default = "default_auth_level")]
    pub auth_level: u8,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            group: String::new(),
            description: String::new(),
            logo: default_logo(),
            host: String::new(),
            port: default_port(),
            username: String::new(),
            redirect_clipboard: true,
            redirect_audio: true,
            redirect_drives: Drives::Off,
            experience: Experience::Auto,
            grab_keys: true,
            auto_reconnect: true,
            auth_level: default_auth_level(),
        }
    }
}

fn default_logo() -> String {
    logos::DEFAULT.into()
}
fn default_port() -> u16 {
    3389
}
fn default_auth_level() -> u8 {
    2
}
fn yes() -> bool {
    true
}

impl Session {
    /// Identifies the entry in the file.
    pub fn key(&self) -> &str {
        if self.id.is_empty() { &self.name } else { &self.id }
    }

    /// Name of the saved password. Renaming a session keeps it; a changed host does not get the
    /// password of the old one.
    pub fn account(&self, user: &str) -> String {
        format!("tabtsc:{user}@{}:{}", self.host.trim(), self.port).to_lowercase()
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default, rename = "session")]
    sessions: Vec<Session>,
}

pub fn parse(text: &str) -> Result<Vec<Session>, String> {
    let file: File = toml::from_str(text).map_err(|e| e.to_string())?;
    let mut seen = HashSet::new();
    for s in &file.sessions {
        if s.host.trim().is_empty() {
            return Err(format!("session \"{}\" has no host", s.name));
        }
        if s.auth_level > 2 {
            return Err(format!("auth_level of session \"{}\" must be 0, 1 or 2", s.name));
        }
        if !seen.insert(s.key()) {
            return Err(format!("there is already a session named \"{}\"", s.key()));
        }
    }
    Ok(file.sessions)
}

/// Next to the exe when a `sessions.toml` is there (portable mode), else `%APPDATA%\tabtsc`.
pub fn dir() -> PathBuf {
    if let Some(d) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf))
        && d.join("sessions.toml").is_file()
    {
        return d;
    }
    PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("tabtsc")
}

/// Creates the commented template on first run.
pub fn load(path: &Path) -> Result<Vec<Session>, String> {
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if let Some(d) = path.parent() {
                fs::create_dir_all(d).map_err(|e| e.to_string())?;
            }
            fs::write(path, TEMPLATE).map_err(|e| e.to_string())?;
            TEMPLATE.to_string()
        }
        Err(e) => return Err(e.to_string()),
    };
    parse(text.trim_start_matches('\u{feff}'))
}

/// Writes the whole file or nothing.
pub fn replace(path: &Path, text: &str) -> Result<(), String> {
    use std::io::Write;
    let tmp = path.with_extension("toml.tmp");
    let write = || {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)
    };
    write().map_err(|e: io::Error| e.to_string())
}

/// One change to the session list. `key` is the entry's [`Session::key`] before the change.
pub enum Change<'a> {
    /// Sets the user name.
    Login { key: &'a str, user: &'a str },
    Add(&'a Session),
    Update { key: &'a str, session: &'a Session },
    Remove { key: &'a str },
}

pub fn apply(path: &Path, change: Change) -> Result<(), String> {
    let old = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let new = edited(&old, change)?;
    parse(&new)?; // also refuses duplicate names
    if new == old { Ok(()) } else { replace(path, &new) }
}

fn edited(text: &str, change: Change) -> Result<String, String> {
    use toml_edit::{ArrayOfTables, DocumentMut, Item, Table};
    let mut doc: DocumentMut = text.trim_start_matches('\u{feff}').parse().map_err(|e| format!("{e}"))?;
    let mut end = String::new();
    if !doc.contains_key("session") {
        doc.insert("session", Item::ArrayOfTables(ArrayOfTables::new()));
    }
    if matches!(change, Change::Add(_)) {
        // comments at the end of the file stay above the new entry
        end = doc.trailing().as_str().unwrap_or("").to_string();
        doc.set_trailing("");
    }
    let list = doc["session"].as_array_of_tables_mut().ok_or("the sessions are not written as [[session]], cannot change them")?;
    let find = |list: &ArrayOfTables, key: &str| {
        let of = |t: &Table, k: &str| t.get(k).and_then(Item::as_str).unwrap_or_default().to_string();
        list.iter()
            .position(|t| {
                let id = of(t, "id");
                (if id.is_empty() { of(t, "name") } else { id }) == key
            })
            .ok_or_else(|| format!("session \"{key}\" not found"))
    };
    match change {
        Change::Login { key, user } => {
            let i = find(list, key)?;
            set(list.get_mut(i).unwrap(), "username", user, "");
        }
        Change::Add(s) => {
            let mut t = Table::new();
            t.decor_mut().set_prefix(format!("{end}\n"));
            write_session(&mut t, s);
            list.push(t);
        }
        Change::Update { key, session } => {
            let i = find(list, key)?;
            write_session(list.get_mut(i).unwrap(), session);
        }
        Change::Remove { key } => {
            let i = find(list, key)?;
            // what stands above the first entry is about the file, not about that entry
            let above = list.get(i).unwrap().decor().prefix().and_then(|p| p.as_str()).map(str::to_string);
            list.remove(i);
            if let (0, Some(above)) = (i, above) {
                match list.get_mut(0) {
                    Some(next) => {
                        let own = next.decor().prefix().and_then(|p| p.as_str()).unwrap_or("").to_string();
                        next.decor_mut().set_prefix(format!("{}\n{}", above.trim_end(), own));
                    }
                    None => {
                        let rest = doc.trailing().as_str().unwrap_or("").to_string();
                        doc.set_trailing(format!("{}\n{rest}", above.trim_end()));
                    }
                }
            }
        }
    }
    Ok(doc.to_string())
}

fn write_session(t: &mut toml_edit::Table, s: &Session) {
    set(t, "name", s.name.as_str(), "");
    set(t, "group", s.group.as_str(), "");
    set(t, "description", s.description.as_str(), "");
    set(t, "logo", s.logo.as_str(), logos::DEFAULT);
    set(t, "host", s.host.as_str(), "");
    set(t, "port", s.port as i64, default_port() as i64);
    set(t, "username", s.username.as_str(), "");
    let d = Session::default();
    set(t, "redirect_clipboard", s.redirect_clipboard, d.redirect_clipboard);
    set(t, "redirect_audio", s.redirect_audio, d.redirect_audio);
    set(t, "redirect_drives", s.redirect_drives.value(), d.redirect_drives.value());
    set(t, "experience", s.experience.name(), d.experience.name());
    set(t, "grab_keys", s.grab_keys, d.grab_keys);
    set(t, "auto_reconnect", s.auto_reconnect, d.auto_reconnect);
    set(t, "auth_level", s.auth_level as i64, d.auth_level as i64);
}

/// Sets a value unless it already is in effect; a comment behind it stays.
fn set<V: Into<toml_edit::Value>>(t: &mut toml_edit::Table, key: &str, value: V, default: V) {
    let plain = |v: &toml_edit::Value| v.clone().decorated("", "").to_string();
    let mut value = value.into();
    match t.get(key).and_then(|i| i.as_value()) {
        Some(old) => {
            // compare what they mean, not how they are quoted
            if old.as_str().map_or_else(|| plain(old) == plain(&value), |o| Some(o) == value.as_str()) {
                return;
            }
            *value.decor_mut() = old.decor().clone();
        }
        None if plain(&default.into()) == plain(&value) => return,
        None => {}
    }
    t[key] = toml_edit::Item::Value(value);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_and_its_example_parse() {
        assert!(parse(TEMPLATE).unwrap().is_empty());
        // uncomment everything from [[session]] down to the last key
        let start = TEMPLATE.find("# [[session]]").unwrap();
        let end = TEMPLATE.find("#\n# Passwords are not kept").unwrap();
        let example: String =
            TEMPLATE[start..end].lines().map(|l| format!("{}\n", l.trim_start_matches("# "))).collect();
        let s = parse(&example).unwrap();
        assert_eq!(s[0].username, r"CORP\admin");
        assert_eq!(s[0].port, 3389);
    }

    #[test]
    fn drives_are_a_switch_or_a_list() {
        let read = |v: &str| {
            parse(&format!("[[session]]\nname='a'\nhost='h'\nredirect_drives={v}")).map(|s| s[0].redirect_drives.clone())
        };
        assert_eq!(read("true").unwrap(), Drives::All);
        assert_eq!(read("false").unwrap(), Drives::Off);
        assert_eq!(read("[]").unwrap(), Drives::Off);
        let some = read(r"['d', 'C:\', 'Later']").unwrap();
        assert_eq!(some, Drives::only(['C', 'D'], true));
        assert!(some.includes('c') && !some.includes('E'));
        assert_eq!(some.describe(), "C:, D:, later");
        assert!(read("['CD']").unwrap_err().contains("CD"));
        assert!(read("['']").is_err() && read("3").is_err());
    }

    #[test]
    fn new_settings_survive_an_edit() {
        let mut s = parse(TWO).unwrap()[0].clone();
        s.logo = "linux".into();
        s.description = "数据库 \"主\"".into();
        s.redirect_drives = Drives::only(['D'], false);
        s.experience = Experience::Low;
        s.redirect_audio = false;
        let out = edited(TWO, Change::Update { key: "a", session: &s }).unwrap();
        assert!(out.contains(r#"redirect_drives = ["D:"]"#), "{out}");
        assert_eq!(parse(&out).unwrap()[0], s);
        s.redirect_drives = Drives::Off;
        s.experience = Experience::Auto;
        s.redirect_audio = true;
        let back = edited(&out, Change::Update { key: "a", session: &s }).unwrap();
        assert_eq!(parse(&back).unwrap()[0], s);
        assert!(parse("[[session]]\nname='a'\nhost='h'\nexperience='best'").is_err());
        assert_eq!(Experience::ALL.map(|e| e as usize), [0, 1, 2, 3]);
    }

    #[test]
    fn rejects_bad_files() {
        assert!(parse("[[session]]\nname='a'\nhost='h'\n[[session]]\nname='a'\nhost='h'").is_err());
        assert!(parse("[[session]]\nname='a'\nhost=' '").is_err());
        assert!(parse("[[session]]\nname='a'\nhost='h'\nprot=1").is_err());
    }

    const TWO: &str = "# top\n\n[[session]]\nname = 'a' # keep\nhost = 'h' # why\n\n# about b\n[[session]]\nid = 'x'\nname = 'b'\nhost = 'h2'\nusername = 'D\\u'\n";

    #[test]
    fn setting_login_keeps_comments_and_other_entries() {
        let login = |text: &str, key| edited(text, Change::Login { key, user: r"D\v" });
        let out = login(TWO, "x").unwrap();
        assert!(out.contains("# top") && out.contains("# keep"));
        let s = parse(&out).unwrap();
        assert_eq!((s[0].username.as_str(), s[1].username.as_str()), ("", r"D\v"));
        assert_eq!(login(&out, "x").unwrap(), out);
        assert!(login(TWO, "nope").is_err());
    }

    #[test]
    fn update_changes_only_what_differs() {
        let mut s = parse(TWO).unwrap()[0].clone();
        s.host = "new".into();
        s.port = 3390;
        let out = edited(TWO, Change::Update { key: "a", session: &s }).unwrap();
        assert!(out.contains("name = 'a' # keep\nhost = \"new\" # why\n"), "{out}");
        assert!(!out.contains("redirect"));
        let back = parse(&out).unwrap();
        assert_eq!(back[0], s);
        assert_eq!(back[1], parse(TWO).unwrap()[1]);
        // single-quoted strings are not rewritten when nothing changed
        assert!(out.contains(r"username = 'D\u'"));
    }

    #[test]
    fn add_works_on_every_starting_point() {
        let s = Session { name: "n\"引号".into(), host: "h".into(), auth_level: 0, ..Default::default() };
        for start in ["", TEMPLATE, TWO] {
            let out = edited(start, Change::Add(&s)).unwrap();
            assert!(out.starts_with(start.trim_end()), "{out}");
            assert_eq!(parse(&out).unwrap().last().unwrap(), &s);
        }
        assert!(parse(&edited(TWO, Change::Add(&Session { name: "a".into(), ..s })).unwrap()).is_err());
    }

    #[test]
    fn remove_keeps_the_head_of_the_file() {
        let one = edited(TWO, Change::Remove { key: "a" }).unwrap();
        assert!(one.contains("# top") && one.contains("# about b"), "{one}");
        assert_eq!(parse(&one).unwrap(), parse(TWO).unwrap()[1..]);
        let none = edited(&one, Change::Remove { key: "x" }).unwrap();
        assert!(none.contains("# top") && parse(&none).unwrap().is_empty(), "{none}");
        let only_b_gone = edited(TWO, Change::Remove { key: "x" }).unwrap();
        assert_eq!(parse(&only_b_gone).unwrap().len(), 1);
    }

    #[test]
    fn account_depends_on_user_host_and_port_only() {
        let s = &parse("[[session]]\nname='a'\nhost=' Srv '").unwrap()[0];
        assert_eq!(s.account(r"D\U"), r"tabtsc:d\u@srv:3389");
    }
}
