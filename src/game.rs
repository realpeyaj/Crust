//! Finds the game being played: the window in front, when it covers its whole screen.
//! It only asks Windows about windows, never the game itself, so anti-cheat has nothing to see.

use windows::Win32::Foundation::*;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{IShellItem2, SHCreateItemFromParsingName};
use windows::core::{BOOL, GUID, HSTRING, PWSTR};

/// Apps that can cover the whole screen without being a game, by file name.
const NOT_GAMES: &[&str] = &[
    "acrobat", "adobe premiere pro", "afterfx", "applicationframehost", "arc", "blender", "brave", "capcut", "chatgpt",
    "chrome", "chromium", "claude", "code", "cursor", "devenv", "discord", "excel", "explorer", "figma", "firefox",
    "flameshot", "floorp", "gamebar", "greenshot", "jellyfinmediaplayer", "kodi", "librewolf", "lightshot", "lockapp",
    "logonui", "medal", "microsoft.media.player", "mpc-be64", "mpc-hc", "mpc-hc64", "mpv", "ms-teams", "msedge", "mstsc",
    "notion", "nvidia app", "nvidia overlay", "obs64", "obsidian", "opera", "photos", "photoshop", "playnite.fullscreenapp",
    "plex", "potplayer", "potplayermini64", "powerpnt", "resolve", "screenclippinghost", "searchhost", "sharex",
    "shellexperiencehost", "slack", "snippingtool", "spotify", "startmenuexperiencehost", "steam", "steamwebhelper",
    "stremio", "teams", "telegram", "textinputhost", "thorium", "vivaldi", "vlc", "waterfox", "whatsapp", "winword",
    "wmplayer", "zen", "zoom",
];

/// Parts of Windows. They have no window of their own to record, or hold those of several apps.
const SYSTEM: &[&str] = &[
    "applicationframehost", "explorer", "gamebar", "lockapp", "logonui", "nvidia overlay", "screenclippinghost", "searchhost",
    "shellexperiencehost", "startmenuexperiencehost", "textinputhost",
];

#[derive(Clone, Copy)]
pub struct Game {
    window: HWND,
    pub process: u32,
}

/// The file of the only game that is recorded. Empty for any game.
static CHOSEN: Mutex<String> = Mutex::new(String::new());
static LAST_PID: AtomicU32 = AtomicU32::new(0);
static LAST_GAME: Mutex<Option<(u32, isize, String, Option<String>)>> = Mutex::new(None);

pub fn choose(file: &str) {
    *CHOSEN.lock().unwrap() = file.into();
}

/// Whether this file is the only game that is recorded.
pub fn is_chosen(file: &str) -> bool {
    !file.is_empty() && *CHOSEN.lock().unwrap() == file
}

/// Like `current`, but when one game was chosen only that one, also in a window.
pub fn recorded() -> Option<Game> {
    let chosen = CHOSEN.lock().unwrap().clone();
    if chosen.is_empty() {
        return current();
    }
    unsafe {
        let window = GetForegroundWindow();
        let game = Game { window, process: process_of(window) };
        (!window.is_invalid() && is_big(window) && game.file()? == chosen).then_some(game)
    }
}

/// The open programs, as files and names, with those that may be games first. Looks at every window, so only for the settings.
pub fn open() -> Vec<(String, String)> {
    unsafe extern "system" fn add(window: HWND, found: LPARAM) -> BOOL {
        unsafe {
            let found = &mut *(found.0 as *mut Vec<(String, String)>);
            let mut hidden = 0u32;
            let _ = DwmGetWindowAttribute(window, DWMWA_CLOAKED, &mut hidden as *mut _ as _, 4);
            let small = !IsIconic(window).as_bool() && !is_big(window);
            let tool = GetWindowLongW(window, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0;
            let game = Game { window, process: process_of(window) };
            if IsWindowVisible(window).as_bool()
                && hidden == 0
                && !small
                && !tool
                && game.process != GetCurrentProcessId()
                && let (Some(name), Some(file)) = (game.name(), game.file())
                && !SYSTEM.contains(&file.as_str())
                && !found.iter().any(|f| f.0 == file)
            {
                found.push((file, name));
            }
            true.into()
        }
    }
    let mut found: Vec<(String, String)> = Vec::new();
    let _ = unsafe { EnumWindows(Some(add), LPARAM(&mut found as *mut _ as isize)) };
    found.sort_by_key(|f| NOT_GAMES.contains(&f.0.as_str()));
    found
}

fn process_of(window: HWND) -> u32 {
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
    process
}

/// The picture that a game shows while it starts is not worth recording.
fn is_big(window: HWND) -> bool {
    let mut r = RECT::default();
    unsafe { GetClientRect(window, &mut r) }.is_ok() && r.right >= 480 && r.bottom >= 360
}

fn remember(game: Game) {
    if LAST_PID.load(Ordering::Relaxed) == game.process {
        return;
    }
    if let Some(name) = game.name() {
        let exe = unsafe { path_of(game.process) };
        if let Ok(mut last) = LAST_GAME.lock() {
            *last = Some((game.process, game.window.0 as isize, name, exe));
            LAST_PID.store(game.process, Ordering::Relaxed);
        }
    }
}

unsafe fn window_game(window: HWND, me: u32) -> Option<Game> {
    unsafe {
        if window.is_invalid() || !IsWindowVisible(window).as_bool() || IsIconic(window).as_bool() || !covers_screen(window) {
            return None;
        }
        let process = process_of(window);
        if process == 0 || process == me {
            return None;
        }
        // Without a file name it can't be told apart from an app of Windows itself.
        let name = file_name(process)?;
        (!NOT_GAMES.contains(&name.as_str())).then_some(Game { window, process })
    }
}

/// The game in front, if there is one.
pub fn current() -> Option<Game> {
    let found = unsafe { window_game(GetForegroundWindow(), GetCurrentProcessId()) };
    if let Some(game) = found {
        remember(game);
    }
    found
}

/// The active game's window, name, and executable path for the Settings banner, even while Alt+Tabbed into Crust.
/// Only called while the Settings window is open.
pub fn active() -> Option<(HWND, String, Option<String>)> {
    if let Some(g) = recorded() {
        return Some((g.window, g.name()?, unsafe { path_of(g.process) }));
    }
    if let Ok(mut last) = LAST_GAME.lock()
        && let Some((pid, hwnd, name, exe)) = last.as_ref()
    {
        if (Game { window: HWND(*hwnd as _), process: *pid }).is_running() {
            return Some((HWND(*hwnd as _), name.clone(), exe.clone()));
        }
        *last = None;
        LAST_PID.store(0, Ordering::Relaxed);
    }
    let found = find_visible_game()?;
    remember(found);
    Some((found.window, found.name()?, unsafe { path_of(found.process) }))
}

/// Finds a visible fullscreen game in Z-order when Settings is opened while Alt+Tabbed.
fn find_visible_game() -> Option<Game> {
    struct Search {
        me: u32,
        found: Option<Game>,
    }
    unsafe extern "system" fn each(window: HWND, param: LPARAM) -> BOOL {
        let search = unsafe { &mut *(param.0 as *mut Search) };
        if let Some(game) = unsafe { window_game(window, search.me) } {
            search.found = Some(game);
            return BOOL(0);
        }
        BOOL(1)
    }
    let mut search = Search { me: unsafe { GetCurrentProcessId() }, found: None };
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&raw mut search as isize)) };
    search.found
}

unsafe fn covers_screen(window: HWND) -> bool {
    unsafe {
        // A maximized app has a title bar, while borderless fullscreen games (such as GLFW/Minecraft)
        // sometimes keep WS_CAPTION alongside WS_POPUP. The desktop belongs to explorer, which is on the list.
        let style = GetWindowLongW(window, GWL_STYLE) as u32;
        if style & WS_CAPTION.0 == WS_CAPTION.0 && style & WS_POPUP.0 == 0 {
            return false;
        }
        let (mut r, mut screen) = (RECT::default(), MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() });
        if GetWindowRect(window, &mut r).is_err()
            || !GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &mut screen).as_bool()
        {
            return false;
        }
        let s = screen.rcMonitor;
        r.left <= s.left && r.top <= s.top && r.right >= s.right && r.bottom >= s.bottom
    }
}

/// Lowercase, without the folder and `.exe`.
unsafe fn file_name(process: u32) -> Option<String> {
    let path = unsafe { path_of(process) }?;
    Some(std::path::Path::new(&path).file_stem()?.to_string_lossy().to_lowercase())
}

/// What an app calls itself, like "Google Chrome".
unsafe fn app_name(path: &str) -> Option<String> {
    const DESCRIPTION: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x0cef7d53_fa64_11d1_a203_0000f81fedee), pid: 3 };
    unsafe {
        let item: IShellItem2 = SHCreateItemFromParsingName(&HSTRING::from(path), None).ok()?;
        let text = item.GetString(&DESCRIPTION).ok()?;
        let name = text.to_string().ok();
        CoTaskMemFree(Some(text.0 as _));
        clean(&name?)
    }
}

unsafe fn path_of(process: u32) -> Option<String> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process).ok()?;
        let (mut text, mut length) = ([0u16; 1024], 1024);
        let found = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, PWSTR(text.as_mut_ptr()), &mut length);
        let _ = CloseHandle(handle);
        found.ok()?;
        Some(String::from_utf16_lossy(&text[..length as usize]))
    }
}

/// The Discord that started the others. Its sound comes from one of those.
pub fn discord() -> Option<Game> {
    let mut found = Vec::new();
    unsafe {
        let list = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(list, &mut entry);
        while more.is_ok() {
            let name = String::from_utf16_lossy(entry.szExeFile.split(|c| *c == 0).next().unwrap_or_default()).to_lowercase();
            if ["discord.exe", "discordptb.exe", "discordcanary.exe"].contains(&name.as_str()) {
                found.push((entry.th32ProcessID, entry.th32ParentProcessID));
            }
            more = Process32NextW(list, &mut entry);
        }
        let _ = CloseHandle(list);
    }
    first_one(&found).map(|process| Game { window: HWND::default(), process })
}

/// Of processes with their parents, the one whose parent is not among them.
fn first_one(all: &[(u32, u32)]) -> Option<u32> {
    all.iter().find(|(_, parent)| !all.iter().any(|p| p.0 == *parent)).map(|p| p.0)
}

/// Games with DirectX whose window looks like one for OpenGL.
const DIRECTX: &[&str] = &["cs2", "dota2"];

impl Game {
    #[cfg(test)]
    pub fn of(process: u32) -> Self {
        Game { window: HWND::default(), process }
    }

    /// Whether it may draw with OpenGL, like Minecraft and Counter-Strike 1.6. Windows does not tell, but such a window
    /// keeps its own device context. Some games with DirectX do too, those of Unreal Engine don't. Genshin Impact does, and
    /// games made with Unity use DirectX unless they are told otherwise.
    pub fn may_be_opengl(&self) -> bool {
        unsafe {
            let mut class = [0; 32];
            let length = GetClassNameW(self.window, &mut class) as usize;
            GetClassLongW(self.window, GCL_STYLE) & CS_OWNDC.0 != 0
                && String::from_utf16_lossy(&class[..length]) != "UnityWndClass"
                && !file_name(self.process).is_some_and(|n| DIRECTX.contains(&n.as_str()))
        }
    }

    pub fn window(&self) -> HWND {
        self.window
    }

    pub fn monitor(&self) -> HMONITOR {
        unsafe { MonitorFromWindow(self.window, MONITOR_DEFAULTTONEAREST) }
    }

    /// Whether its window can be recorded, also behind other ones. A minimized game draws nothing.
    pub fn is_shown(&self) -> bool {
        !self.is_hidden() && is_big(self.window)
    }

    /// Minimized, or closed while its program stays in the tray.
    pub fn is_hidden(&self) -> bool {
        unsafe { IsIconic(self.window).as_bool() || !IsWindowVisible(self.window).as_bool() }
    }

    pub fn is_running(&self) -> bool {
        unsafe {
            match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, self.process) {
                Ok(handle) => {
                    let mut code = 0;
                    let known = GetExitCodeProcess(handle, &mut code);
                    let _ = CloseHandle(handle);
                    known.is_err() || code == STILL_ACTIVE.0 as u32
                }
                // Any other error means that it is there, but may not be opened.
                Err(e) => e.code() != ERROR_INVALID_PARAMETER.to_hresult(),
            }
        }
    }

    /// Its file, lowercase and without the folder and `.exe`.
    pub fn file(&self) -> Option<String> {
        unsafe { file_name(self.process) }
    }

    /// Whether its title may be that of a document or a page: a game seldom has a title bar.
    pub fn has_title_bar(&self) -> bool {
        unsafe { GetWindowLongW(self.window, GWL_STYLE) as u32 & WS_CAPTION.0 == WS_CAPTION.0 }
    }

    /// Its window title, made safe for a file name. Of an app its own name, because the title is what the user looks at.
    pub fn name(&self) -> Option<String> {
        if let Some(file) = self.file().filter(|f| NOT_GAMES.contains(&f.as_str())) {
            return unsafe { path_of(self.process).and_then(|p| app_name(&p)) }.or_else(|| clean(&file));
        }
        let mut text = [0u16; 256];
        let length = unsafe { GetWindowTextW(self.window, &mut text) };
        clean(&String::from_utf16_lossy(&text[..length.max(0) as usize]))
    }
}

fn clean(title: &str) -> Option<String> {
    // "Minecraft 1.21 - Multiplayer" would make a folder for each part of the game.
    let title = title.split(" - ").next().unwrap_or_default();
    let safe: String = title.chars().filter(|c| c.is_alphanumeric() || " .,'&()!+-_".contains(*c)).take(60).collect();
    // Windows does not allow a dot or space at the end.
    let name = safe.split_whitespace().collect::<Vec<_>>().join(" ").trim_end_matches(['.', ' ']).to_string();
    let first = name.split('.').next().unwrap_or_default().to_uppercase();
    let reserved = matches!(first.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || first.len() == 4 && (first.starts_with("COM") || first.starts_with("LPT")) && first.ends_with(|c: char| c.is_ascii_digit());
    name.contains(char::is_alphanumeric).then(|| if reserved { format!("{name}_") } else { name })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_become_safe_folder_names() {
        for (title, name) in [
            ("VALORANT  ", Some("VALORANT")),
            ("Counter-Strike 2", Some("Counter-Strike 2")),
            ("Minecraft* 1.21 - Multiplayer", Some("Minecraft 1.21")),
            ("Tom Clancy's: Siege\u{2122}", Some("Tom Clancy's Siege")),
            ("..\\..\\Windows", Some("....Windows")),
            ("What?...", Some("What")),
            ("NUL", Some("NUL_")),
            ("com1.exe", Some("com1.exe_")),
            ("", None),
            ("..", None),
        ] {
            assert_eq!(clean(title).as_deref(), name, "{title}");
        }
    }

    #[test]
    fn a_chosen_game_is_the_only_one() {
        choose("no such game");
        assert!(recorded().is_none());
        choose("");
        let open = open();
        assert!(open.iter().all(|(file, name)| !SYSTEM.contains(&file.as_str()) && !name.is_empty()));
        assert!(open.is_sorted_by_key(|(file, _)| NOT_GAMES.contains(&file.as_str())), "games come first");
    }

    #[test]
    fn apps_go_by_their_own_name() {
        unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED).unwrap() };
        let name = unsafe { app_name(r"C:\Windows\explorer.exe") };
        assert!(name.is_some_and(|n| n != "explorer"), "the description");
        assert_eq!(unsafe { app_name(r"C:\no such file.exe") }, None);
    }

    #[test]
    fn finds_the_discord_that_started_the_others() {
        assert_eq!(first_one(&[]), None);
        assert_eq!(first_one(&[(200, 100), (100, 42), (400, 200)]), Some(100));
    }

    #[test]
    fn tells_opengl_games_apart() {
        unsafe extern "system" fn plain(w: HWND, m: u32, a: WPARAM, l: LPARAM) -> LRESULT {
            unsafe { DefWindowProcW(w, m, a, l) }
        }
        for (class, style, opengl) in [(windows::core::w!("CrustOpenGl"), CS_OWNDC | CS_HREDRAW, true), (windows::core::w!("CrustOther"), CS_DBLCLKS, false), (windows::core::w!("UnityWndClass"), CS_OWNDC, false)] {
            unsafe {
                RegisterClassW(&WNDCLASSW { style, lpfnWndProc: Some(plain), lpszClassName: class, ..Default::default() });
                let window = CreateWindowExW(Default::default(), class, None, WS_POPUP, 0, 0, 64, 64, None, None, None, None).unwrap();
                assert_eq!(Game { window, process: 0 }.may_be_opengl(), opengl);
                let _ = DestroyWindow(window);
            }
        }
    }

    #[test]
    fn knows_when_a_process_ended() {
        assert!(Game::of(std::process::id()).is_running());
        let mut child = std::process::Command::new("cmd").args(["/c", "exit"]).spawn().unwrap();
        child.wait().unwrap();
        assert!(!Game::of(child.id()).is_running());
    }
}
