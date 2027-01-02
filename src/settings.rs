//! The settings window: groups on the left, their names and values on the right, drawn by the app itself. It exists only while open.

use crate::audio::MUTED;
use crate::buffer::SECOND;
use crate::config::{self, ACTIVE, Apart, Config, GAME, GpuMode, Hotkey, Noise};
use crate::others::{self, Others};
use crate::screens;
use crate::status;
use crate::trim::{self, End, Trimmer};
use crate::update::{self, Release};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::GdiPlus::{
    DashCapFlat, CombineModeReplace, FillModeAlternate, GdipSetClipRectI, GdipAddPathArc, GdipClosePathFigure, GdipCreateBitmapFromFile, GdipCreateBitmapFromHBITMAP, GdipCreateBitmapFromScan0, GdipCreateTexture, GdipDisposeImage, GdipDrawImageRectRectI, GdipFillRectangle, GdipGetImageGraphicsContext, GdipGetImageHeight, GdipGetImageWidth, GdipTranslateTextureTransform, GpPath, MatrixOrderPrepend, WrapModeClamp, GdipCreateFromHDC, GdipCreateLineBrush, GdipCreatePath, GdipCreatePen1,
    GdipCreateSolidFill, GdipDeleteBrush, GdipDeleteGraphics, GdipDeletePath, GdipDeletePen, GdipDrawBezier, GdipDrawEllipse, GdipDrawLine, GdipDrawLines, GdipDrawPolygon,
    GdipDrawPath, GdipFillEllipse, GdipFillPath, GdipFillPolygon, GdipSetInterpolationMode, GdipSetPenLineCap197819, GdipSetPenLineJoin, GdipSetSmoothingMode, GdiplusShutdown, GdiplusStartup,
    GdiplusStartupInput, GpGraphics, InterpolationModeHighQualityBicubic, InterpolationModeNearestNeighbor, LineCapRound, LineJoinRound, PointF, SmoothingModeAntiAlias, UnitPixel,
    WrapModeTileFlipXY,
};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Result, w};

// The windows crate has it under the common controls, which nothing else here needs.
const WM_MOUSELEAVE: u32 = 0x02A3;
/// The new version is downloaded.
const WM_FETCHED: u32 = WM_APP;
/// A trimmed clip is ready.
pub const WM_TRIMMED: u32 = WM_APP + 1;
/// The next picture of the clip that is played while trimming.
pub const WM_PLAYS: u32 = WM_APP + 8;
/// The timer that looks whether other recorders closed.
const CLOSED: usize = 2;
/// The timer that refreshes the sidebar live game banner while Settings is open.
const LIVE: usize = 3;
/// The timer that refreshes the live microphone level meter while on the Audio page.
const MIC_METER: usize = 4;

// Colours as 0xRRGGBB.
const BACK: u32 = 0x111113;
const SIDE: u32 = 0x0C0C0E;
/// Behind the rows that belong together.
const GROUP: u32 = 0x18181B;
const LINE: u32 = 0x25252A;
const SELECTED: u32 = 0x1F1F23;
const TEXT: u32 = 0xE8E8EA;
const WHITE: u32 = 0xFFFFFF;
const DIM: u32 = 0x9C9CA2;
const TRACK: u32 = 0x3A3A3F;
/// The middle of the orange in the app's icon.
const ACCENT: u32 = 0xF0702C;
/// What is filled with the accent goes softly from the first to the second.
const SOFT: (u32, u32) = (0xF78B3C, 0xE8501F);
/// A filled button under the mouse.
const BRIGHT: (u32, u32) = (0xFFA25C, 0xF26A3A);
const ERROR: u32 = 0xFF7070;

// Positions are for a 96 DPI screen and scaled when used.
/// The size the controls are placed for. They move when the window is another size.
const WIDTH: i32 = 620;
const HEIGHT: i32 = 684;
/// The smallest size where everything still fits.
const MIN: (i32, i32) = (580, 684);
const HEADER_HEIGHT: i32 = 56;
const SIDE_WIDTH: i32 = 168;
const LEFT: i32 = 192;
/// Height of the sidebar game banner behind the Crust logo, and how far sidebar items shift down when it is shown.
const BANNER_H: i32 = 104;
const BANNER_SHIFT: i32 = 44;
/// Free space at the right side.
const MARGIN: i32 = 20;
/// Free space between the edge of a group and its rows.
const INSET: i32 = 14;

/// Rows that belong together: their title, and where the first one starts and each one ends.
type Group = (&'static str, &'static [i32]);
/// Every page: its name and its groups.
const PAGES: [(&str, &[Group]); 7] = [
    ("Recording", &[("Instant replay", &[84, 162, 202]), ("Display", &[236, 276, 316, 356]), ("Quality", &[390, 452, 492, 532, 572, 612])]),
    ("Clips", &[]),
    ("Screenshots", &[]),
    ("Audio", &[("PC", &[80, 120, 160, 214, 268]), ("Microphone", &[300, 340, 394, 434, 474, 514]), ("Crust", &[546, 604])]),
    ("Hotkeys", &[("Clips", &[84, 124, 164, 204, 244]), ("On and off", &[278, 318, 358])]),
    ("Settings", &[("Start", &[76, 110, 144]), ("Files", &[170, 204, 238, 272, 306]), ("Discord", &[332, 366, 400]), ("Performance", &[426, 460, 494, 528]), ("Update", &[554, 588])]),
    ("Help", &[("Found a problem?", &[84, 124, 164]), ("Support", &[198, 238, 278])]),
];
const RECORDING: usize = 0;
const CLIPS: usize = 1;
const SCREENSHOTS: usize = 2;
const SOUND: usize = 3;
const HOTKEYS: usize = 4;
const APP: usize = 5;
const HELP: usize = 6;
/// Controls with this are on every page.
const ALL: usize = 7;
/// The narrowest a clip's card gets, the space between two and the room under the picture.
const CARD: i32 = 170;
const GAP: i32 = 14;
const CAPTION: i32 = 48;
/// Bottom of the search/sort toolbar on the Clips and Screenshots pages.
const CLIPS_BAR_BOTTOM: i32 = 88;
/// Where the first row of clips starts.
const CLIPS_TOP: i32 = 116;
/// The size clips' pictures are made in.
const PICTURE: (i32, i32) = (288, 162);
/// How close to the edge the mouse resizes the window.
const EDGE: i32 = 6;
const CLEARS: &str = "clears the replay so far and ends a recording. Its file is kept.";

// Fonts, in the order they are created.
const TITLE: usize = 0;
const PLAIN: usize = 1;
const SMALL: usize = 2;
const HEADING: usize = 3;
const ICON: usize = 4;

const BITRATES: std::ops::RangeInclusive<u32> = 1..=150;
const QUALITIES: [(u32, &str); 5] =
    [(5, "Very low"), (10, "Low"), (20, "Medium"), (28, "High"), (50, "Very high")];
const STORAGES: [&str; 2] = ["RAM", "Drive"];
const SOURCES: [&str; 2] = ["Display", "Window"];
/// The first one is H.264, the second HEVC.
const DISCORD_FORMATS: [&str; 2] = ["H.264 (plays everywhere)", "HEVC (sharper)"];
const PC_SOUNDS: [&str; 4] = ["Everything", "Game + Discord", "Game only", "Off"];
/// How good every picture has to look. Lower is better.
const CONSTANT: [(u32, &str); 3] = [(28, "Constant, small"), (23, "Constant"), (19, "Constant, sharp")];
const SEPARATE: [(Apart, &str); 3] = [(Apart::No, "Off"), (Apart::Files, "Sound files"), (Apart::Tracks, "Extra tracks")];
const GPUS: [(GpuMode, &str); 3] = [(GpuMode::Auto, "Auto (save battery)"), (GpuMode::Dedicated, "Dedicated GPU"), (GpuMode::Integrated, "Integrated GPU")];
const NOISES: [(Noise, &str); 3] = [(Noise::Off, "Off"), (Noise::Low, "Low"), (Noise::High, "High")];
const STORAGE_LIMITS: [(u32, &str); 7] = [(0, "Unlimited"), (10, "10 GB"), (25, "25 GB"), (50, "50 GB"), (100, "100 GB"), (200, "200 GB"), (500, "500 GB")];
const CLIP_SORTS: [&str; 3] = ["Newest", "Oldest", "Largest"];
/// In the list of sizes, where the user types one.
const CUSTOM: &str = "Custom...";
const RATES: [Option<u32>; 7] = [Some(30), Some(50), Some(60), Some(120), Some(144), Some(240), None];
/// None is the game's own size.
const SIZES: [Option<(u32, u32)>; 6] =
    [None, Some((1280, 720)), Some((1600, 900)), Some((1920, 1080)), Some((2560, 1440)), Some((3840, 2160))];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Item {
    /// Opens a group.
    Page(usize),
    Minimize,
    /// Fills the screen, or goes back to the size before.
    Maximize,
    Close,
    Stretch,
    Hevc,
    Mouse,
    Length,
    Quality,
    /// A display or a window.
    Source,
    /// Which one.
    Monitor,
    Resolution,
    Rate,
    Bitrate,
    PcSound,
    PcDevice,
    PcVolume,
    DiscordVolume,
    Mic,
    MicDevice,
    MicVolume,
    MicFile,
    MicNoise,
    OwnVolume,
    SaveKey,
    RecordKey,
    OnOffKey,
    DiscordKey,
    MicKey,
    ShotKey,
    Startup,
    Auto,
    Browse,
    DesktopFolder,
    TrimmedFolder,
    StorageLimit,
    DiscordFormat,
    Status,
    Boost,
    Gpu,
    Storage,
    /// Closes other recorders.
    Recorders,
    /// Looks for a new version, then installs it.
    Update,
    /// Opens the page to report a bug.
    Report,
    /// Shows the log in its folder.
    Log,
    /// Opens the page for donations.
    Discord,
    Donate,
    /// Plays a clip of the list.
    Play(usize),
    /// Copies it for Discord.
    ForDiscord(usize),
    /// Asks first, then deletes it for good, not to the Recycle Bin.
    Delete(usize),
    /// Deletes only the Discord copy of a clip.
    DeleteCopy(usize),
    /// Opens it to cut it shorter.
    Trim(usize),
    /// The picture: plays what will be kept.
    TrimPlay,
    /// Previous or next clip in the list, without leaving the editor.
    TrimPrev,
    TrimNext,
    /// Opens the clip's folder with the file selected.
    TrimReveal,
    /// Inline clip rename button.
    TrimRename,
    /// Toggle to replace the original clip instead of saving a copy.
    TrimReplace,
    /// Transport controls.
    TrimBack5,
    TrimToggle,
    TrimFwd5,
    /// Click or drag anywhere on the timeline to scrub the playhead.
    TrimSeek,
    /// Audio track mute buttons and volume sliders.
    TrimGameMute,
    TrimGameVol,
    TrimMicMute,
    TrimMicVol,
    /// Copies the clip for Discord right from the editor.
    TrimDiscord,
    /// Where the shorter clip starts and stops, and what to do with it.
    TrimStart,
    TrimStop,
    TrimSave,
    TrimBack,
    /// Starts choosing several clips, and what to do with them. Clicking a clip chooses it then.
    Select,
    SelectAll,
    SelectStop,
    DeleteSelected,
    Folder,
    /// Shows only the clips of one game.
    Games,
    /// Filters visible clips or screenshots by name.
    ClipSearch,
    /// Sorts visible clips or screenshots (Newest, Oldest, Largest).
    ClipSort,
    Save,
    Cancel,
}

use Item::*;

/// Every control, its page and its clickable area (left, top, right, bottom), in Tab order.
const ITEMS: [(Item, usize, [i32; 4]); 59] = [
    (Page(RECORDING), ALL, [10, 64, 158, 100]),
    (Page(CLIPS), ALL, [10, 102, 158, 138]),
    (Page(SCREENSHOTS), ALL, [10, 140, 158, 176]),
    (Page(SOUND), ALL, [10, 178, 158, 214]),
    (Page(HOTKEYS), ALL, [10, 216, 158, 252]),
    (Page(APP), ALL, [10, 254, 158, 290]),
    (Page(HELP), ALL, [10, 292, 158, 328]),
    (Length, RECORDING, [206, 136, 586, 160]),
    (Storage, RECORDING, [426, 168, 586, 196]),
    (Source, RECORDING, [316, 242, 394, 270]),
    (Monitor, RECORDING, [400, 242, 586, 270]),
    (Stretch, RECORDING, [550, 282, 586, 310]),
    (Mouse, RECORDING, [550, 322, 586, 350]),
    (Bitrate, RECORDING, [206, 424, 586, 448]),
    (Quality, RECORDING, [426, 458, 586, 486]),
    (Resolution, RECORDING, [426, 498, 586, 526]),
    (Rate, RECORDING, [426, 538, 586, 566]),
    (Hevc, RECORDING, [550, 578, 586, 606]),
    (PcSound, SOUND, [426, 86, 586, 114]),
    (PcDevice, SOUND, [316, 126, 586, 154]),
    (PcVolume, SOUND, [206, 188, 586, 210]),
    (DiscordVolume, SOUND, [206, 242, 586, 264]),
    (MicDevice, SOUND, [316, 306, 586, 334]),
    (MicVolume, SOUND, [206, 368, 586, 390]),
    (Mic, SOUND, [550, 400, 586, 428]),
    (MicFile, SOUND, [426, 440, 586, 468]),
    (MicNoise, SOUND, [426, 480, 586, 508]),
    (OwnVolume, SOUND, [206, 576, 586, 598]),
    (SaveKey, HOTKEYS, [446, 90, 586, 118]),
    (RecordKey, HOTKEYS, [446, 130, 586, 158]),
    (ShotKey, HOTKEYS, [446, 170, 586, 198]),
    (DiscordKey, HOTKEYS, [446, 210, 586, 238]),
    (OnOffKey, HOTKEYS, [446, 284, 586, 312]),
    (MicKey, HOTKEYS, [446, 324, 586, 352]),
    (Startup, APP, [550, 79, 586, 107]),
    (Auto, APP, [550, 113, 586, 141]),
    (Browse, APP, [316, 173, 586, 201]),
    (DesktopFolder, APP, [550, 207, 586, 235]),
    (TrimmedFolder, APP, [550, 241, 586, 269]),
    (StorageLimit, APP, [426, 275, 586, 303]),
    (DiscordFormat, APP, [366, 335, 586, 363]),
    (Status, APP, [550, 369, 586, 397]),
    (Recorders, APP, [446, 429, 586, 457]),
    (Boost, APP, [550, 463, 586, 491]),
    (Gpu, APP, [386, 497, 586, 525]),
    (Update, APP, [446, 557, 586, 585]),
    (Report, HELP, [446, 90, 586, 118]),
    (Log, HELP, [446, 130, 586, 158]),
    (Discord, HELP, [446, 204, 586, 232]),
    (Donate, HELP, [446, 244, 586, 272]),
    (Games, CLIPS, [242, 14, 392, 42]),
    (Folder, CLIPS, [398, 14, 488, 42]),
    (ClipSearch, CLIPS, [192, 56, 484, 82]),
    (ClipSort, CLIPS, [492, 56, 600, 82]),
    (Save, ALL, [508, 632, 600, 664]),
    (Cancel, ALL, [420, 632, 500, 664]),
    (Minimize, ALL, [500, 10, 536, 46]),
    (Maximize, ALL, [536, 10, 572, 46]),
    (Close, ALL, [572, 10, 608, 46]),
];

/// What a setting does, shown when the mouse rests on its name.
fn about(item: Item) -> Option<&'static str> {
    Some(match item {
        Length => "How much of your game is saved when you press the save key. Longer takes more room.",
        Bitrate => "Higher looks sharper, but makes bigger files and takes more room.",
        Quality => "Quick choices for the bit rate above. Constant gives every picture the same quality, so calm scenes take less room. It needs an NVIDIA card.",
        Source => "Display records all of a monitor. Window records only your game, so your desktop, chats and pop-ups stay out of your clips. To always record the same game, open it first, then pick it.",
        Resolution => "The size of the video. In-game keeps the size your game runs at. Custom lets you type one.",
        Rate => "How smooth the video is, in pictures a second. 60 is good for most games. Higher is heavier for your PC.",
        Stretch => "Stretches the picture over the whole video, so there are no black bars.",
        Hevc => "Files are about a third smaller. Some players and editors can't open them.",
        Mouse => "Shows the mouse in your clips. Turn it off if the mouse disappears in an old game.",
        PcVolume => "How loud the game and other apps are in your clips. What you hear stays the same.",
        DesktopFolder => "Puts clips made without a game in a folder named Desktop, instead of loose between your game folders.",
        TrimmedFolder => "Puts trimmed clips in a folder named Trimmed, separate from your raw clips.",
        StorageLimit => "Automatically deletes your oldest clips when your clips folder grows past this size.",
        DiscordFormat => "H.264 plays for almost everyone. HEVC looks sharper, but some of your friends may see no video or a frozen picture.",
        DiscordVolume => "How loud your friends are in your clips, with Game + Discord.",
        Status => "Your Discord profile shows which game you play and that Crust is on, with a picture of the game if Discord has one. Games that Crust doesn't know show as \"A game\". Only while you play.",
        Boost => "When your PC can't keep up, Crust goes before other apps, so videos skip less. Off leaves more for your game.",
        Gpu => "Which graphics card encodes video. Auto uses the integrated GPU on battery so laptop graphics cards can sleep.",
        PcSound => "Everything is all sound of the output below. Is Discord missing, as with Sonar or Voicemeeter? Pick Game + Discord. Game only leaves out Discord and music while a game is open. Off records just your microphone, if that is on.",
        Mic => "Adds your voice to your clips.",
        PcDevice => "The speakers or headset whose sound is recorded. With Game + Discord or Game only, it doesn't matter while a game is open.",
        MicDevice => "The microphone that is recorded.",
        MicVolume => "How loud your voice is in your clips.",
        MicFile => "Also saves your voice and the game apart, for editing: as two files next to the clip, or as extra tracks inside it. Players still play everything together.",
        MicNoise => "Reduces background fan, hum, and keyboard noise on your microphone.",
        OwnVolume => "How loud Crust's own sounds are, like the one for a saved replay. They play when you let go.",
        RecordKey => "Records everything from the first press until you press it again.",
        SaveKey => "Saves what just happened, as far back as the replay length.",
        ShotKey => "Saves a picture of your screen as a PNG, in the same folder as your clips. Works while Crust is on.",
        DiscordKey => "Makes a copy under 20 MB of your newest clip. Paste it in Discord with Ctrl+V.",
        MicKey => "Leaves your voice out of your clips until you press it again. Works while Record microphone is on, on the Audio page.",
        OnOffKey => "Turns Crust itself on or off. It only keeps a replay while it is on.",
        Browse => "The folder for your clips. Click it to pick another one.",
        Storage => "RAM is best for most PCs. Drive needs less RAM, but writes to your drive all the time.",
        Startup => "Opens Crust with Windows and keeps a replay right away. With the switch below on, it waits for a game first.",
        Report => "Opens a page on GitHub where you can write what happened, and shows the log so you can add it. Needs a free account.",
        Log => "What Crust did and what went wrong, with the time. Good to add when you report a bug.",
        Discord => "Opens our Discord server in your browser. Ask for help, share your clips and tell us what you want next.",
        Donate => "Opens our Ko-fi page in your browser. Crust is free and stays free, so only if you want to.",
        Recorders => "Quits Medal, OBS and Overwolf (Outplayed), because two recorders at once cost more FPS. Finish your recordings in them first.",
        Auto => "Turns Crust on when a game opens, and off when it closes.",
        _ => return None,
    })
}

/// Where everything is in a window of this size.
#[derive(Clone, Copy)]
struct Layout {
    width: i32,
    height: i32,
    /// How far the clips are scrolled down.
    scroll: i32,
    /// Whether there is something to show under the settings: Save and Cancel, or an error.
    footer: bool,
    /// Whether it is the page with screenshots, whose name is longer.
    shots: bool,
    /// Whether the sidebar game banner is active behind the Crust logo (shifts nav items down).
    banner: bool,
    /// Where the ends of the clip that is being trimmed are, from 0 to 1.
    cut: (f32, f32),
}

impl Layout {
    fn right(self) -> i32 {
        self.width - MARGIN
    }

    /// The end of the space for clips.
    fn bottom(self) -> i32 {
        if self.footer { self.height - 60 } else { self.height }
    }

    fn area(self, item: Item) -> [i32; 4] {
        let (dx, dy) = (self.width - WIDTH, self.height - HEIGHT);
        if let TrimPlay | TrimPrev | TrimNext | TrimReveal | TrimRename | TrimReplace | TrimBack5 | TrimToggle | TrimFwd5 | TrimSeek | TrimGameMute | TrimGameVol | TrimMicMute | TrimMicVol | TrimDiscord | TrimStart | TrimStop | TrimSave | TrimBack = item {
            let (r, t) = (self.right(), self.trim_box()[3]);
            let cx = ((LEFT + r) / 2).clamp(LEFT + 168, r - 172);
            let (tl, tr) = self.cut_bounds();
            return match item {
                TrimPrev => [LEFT, 14, LEFT + 28, 42],
                TrimNext => [LEFT + 32, 14, LEFT + 60, 42],
                TrimReveal => [r - 94, 56, r, 78],
                TrimPlay => self.trim_box(),
                TrimBack5 => [cx - 52, t + 10, cx - 20, t + 38],
                TrimToggle => [cx - 16, t + 10, cx + 16, t + 38],
                TrimFwd5 => [cx + 20, t + 10, cx + 52, t + 38],
                TrimSeek => [tl, t + 50, tr, t + 158],
                TrimStart => [self.cut_at(self.cut.0) - 10, t + 66, self.cut_at(self.cut.0), t + 98],
                TrimStop => [self.cut_at(self.cut.1), t + 66, self.cut_at(self.cut.1) + 10, t + 98],
                TrimGameMute => [LEFT + 8, t + 106, LEFT + 26, t + 126],
                TrimGameVol => [LEFT + 64, t + 106, LEFT + 114, t + 126],
                TrimMicMute => [LEFT + 8, t + 134, LEFT + 26, t + 154],
                TrimMicVol => [LEFT + 64, t + 134, LEFT + 114, t + 154],
                TrimRename => [LEFT, t + 172, LEFT + 64, t + 204],
                TrimReplace => [LEFT + 70, t + 172, LEFT + 136, t + 204],
                TrimBack => [r - 216, t + 172, r - 168, t + 204],
                TrimDiscord => [r - 162, t + 172, r - 88, t + 204],
                _ => [r - 82, t + 172, r, t + 204],
            };
        }
        if let Select | SelectAll | SelectStop | DeleteSelected = item {
            let (r, t) = (self.right(), self.height - 52);
            return match item {
                // Next to how many clips there are.
                Select => [r - 46, CLIPS_TOP - 24 - self.scroll, r, CLIPS_TOP - 4 - self.scroll],
                SelectAll => [r - 280, t, r - 200, t + 32],
                SelectStop => [r - 196, t, r - 140, t + 32],
                _ => [r - 132, t, r, t + 32],
            };
        }
        if let Play(n) | ForDiscord(n) | Delete(n) | DeleteCopy(n) | Trim(n) = item {
            let [l, t, r, b] = self.card(n);
            let icons = b - CAPTION + 9;
            return match item {
                Delete(_) => [r - 26, icons, r, icons + 28],
                ForDiscord(_) => [r - 54, icons, r - 28, icons + 28],
                Trim(_) => [r - 82, icons, r - 56, icons + 28],
                DeleteCopy(_) => [r - 110, icons, r - 84, icons + 28],
                _ => [l, t, r, b],
            };
        }
        let [l, t, r, b] = ITEMS.iter().find(|(i, ..)| *i == item).unwrap().2;
        match item {
            Page(_) => {
                let shift = if self.banner { BANNER_SHIFT } else { 0 };
                [l, t + shift, r, b + shift]
            }
            Source => [l, t, r, b],
            Games if self.shots => [l + 58, t, r + dx, b],
            Save | Cancel => [l + dx, t + dy, r + dx, b + dy],
            // These get wider.
            Length | Bitrate | Monitor | PcDevice | MicDevice | MicVolume | PcVolume | OwnVolume | Browse | Games | ClipSearch | DiscordVolume => [l, t, r + dx, b],
            _ => [l + dx, t, r + dx, b],
        }
    }

    /// Where the name of a setting is. Sliders have it above them.
    fn name_area(self, item: Item) -> [i32; 4] {
        let [l, t, r, b] = self.area(item);
        match item {
            // There is a note in between.
            Length => [l, t - 42, r - 80, t - 22],
            Bitrate | MicVolume | PcVolume | DiscordVolume | OwnVolume => [l, t - 24, r - 80, t - 4],
            _ => [LEFT + INSET, t, l - 4, b],
        }
    }

    /// The picture of the clip that is being trimmed. What is under it needs the rest.
    fn trim_box(self) -> [i32; 4] {
        let height = ((self.right() - LEFT) * 9 / 16).min(self.bottom() - 84 - 216).max(160);
        [LEFT, 84, self.right(), 84 + height]
    }

    /// Horizontal pixel span of the timeline track (leaving room on the left for audio track controls).
    fn cut_bounds(self) -> (i32, i32) {
        (LEFT + 120, self.right() - 12)
    }

    /// Where a part of the clip is on the line under its picture.
    fn cut_at(self, part: f32) -> i32 {
        let (l, r) = self.cut_bounds();
        l + (part.clamp(0.0, 1.0) * (r - l) as f32) as i32
    }

    fn columns(self) -> i32 {
        ((self.right() - LEFT + GAP) / (CARD + GAP)).max(1)
    }

    fn card_size(self) -> (i32, i32) {
        let width = (self.right() - LEFT + GAP) / self.columns() - GAP;
        (width, width * 9 / 16 + CAPTION)
    }

    /// A clip with its name under it.
    fn card(self, n: usize) -> [i32; 4] {
        let (width, height) = self.card_size();
        let (column, row) = (n as i32 % self.columns(), n as i32 / self.columns());
        let (l, t) = (LEFT + column * (width + GAP), CLIPS_TOP + row * (height + GAP) - self.scroll);
        [l, t, l + width, t + height]
    }

    fn max_scroll(self, clips: usize) -> i32 {
        let rows = (clips as i32 + self.columns() - 1) / self.columns();
        (CLIPS_TOP + rows * (self.card_size().1 + GAP) - self.bottom()).max(0)
    }

    /// Where the middle of a slider's knob can be: left and right end.
    fn track(self, item: Item) -> (i32, i32) {
        let [l, _, r, _] = self.area(item);
        (l + 7, r - 7)
    }
}

/// The settings being edited.
#[derive(Clone, PartialEq, Debug)]
struct Draft {
    config: Config,
    /// Ids and names, looked up when the page is opened.
    microphones: Vec<(String, String)>,
    outputs: Vec<(String, String)>,
    monitors: Vec<(String, String)>,
    /// The open games and apps, which can be recorded alone.
    open: Vec<(String, String)>,
}

impl Draft {
    fn new(config: &Config) -> Self {
        Draft { config: config.clone(), microphones: Vec::new(), outputs: Vec::new(), monitors: Vec::new(), open: Vec::new() }
    }

    /// What a list has to choose from, as ids and names, and the id it is now. The one chosen in Windows has no id.
    fn choices(&self, item: Item) -> (Vec<(String, String)>, String) {
        let c = &self.config;
        // Their names are their ids.
        let named = |names: Vec<String>| (names.into_iter().map(|n| (n.clone(), n)).collect(), self.label(item));
        let (first, list, current) = match item {
            Quality => return named(QUALITIES.iter().chain(&CONSTANT).map(|q| q.1.into()).collect()),
            Resolution => {
                let all = sizes(screens::size(&c.monitor)).into_iter().map(size_name).chain([CUSTOM.into()]);
                let (all, now) = named(all.collect());
                let known = all.iter().any(|(id, _): &(String, String)| *id == now);
                return (all, if known { now } else { CUSTOM.into() });
            }
            MicFile => return named(SEPARATE.map(|s| s.1.into()).into()),
            MicNoise => return named(NOISES.map(|n| n.1.into()).into()),
            StorageLimit => return named(STORAGE_LIMITS.map(|s| s.1.into()).into()),
            Storage => return named(STORAGES.map(String::from).into()),
            Source => return named(SOURCES.map(String::from).into()),
            DiscordFormat => return named(DISCORD_FORMATS.map(String::from).into()),
            Gpu => return named(GPUS.map(|g| g.1.into()).into()),
            PcSound => return named(PC_SOUNDS.map(String::from).into()),
            Rate => {
                let all = RATES.map(|n| match n {
                    Some(n) => (n.to_string(), format!("{n} FPS")),
                    None => ("auto".into(), "Match Hz".into()),
                });
                return (all.into(), c.fps.map_or("auto".into(), |n| n.to_string()));
            }
            Monitor if config::only_window(&c.monitor) => {
                // The chosen one stays on the list while it is closed. The title of a game can change, its file doesn't.
                let chosen = config::chosen(&c.monitor);
                let open = self.open.iter().filter(|g| chosen.is_none_or(|(file, _)| file != g.0));
                let one = chosen.map(|(file, name)| (file.to_string(), name.to_string())).into_iter().chain(open.cloned());
                let one = one.map(|(file, name)| (format!("game:{file}/{name}"), name));
                return (std::iter::once((GAME.into(), ANY_GAME.into())).chain(one).collect(), c.monitor.clone());
            }
            Monitor => {
                // With one monitor there is nothing to pick between them, unless it was picked before.
                let many = self.monitors.len() > 1;
                let all = [("", self.main_name()), (ACTIVE, PLAYING_ON)];
                let all = all.into_iter().filter(|(id, _)| many || *id != ACTIVE || c.monitor == ACTIVE).map(|(id, name)| (id.into(), name.into()));
                let monitors = self.monitors.iter().filter(|m| many || m.0 == c.monitor).cloned();
                return (all.chain(monitors).collect(), c.monitor.clone());
            }
            PcDevice => ("Windows default", &self.outputs, &c.output_device),
            _ => ("Windows default", &self.microphones, &c.mic_device),
        };
        let mut all = vec![(String::new(), first.to_string())];
        all.extend(list.iter().cloned());
        (all, current.clone())
    }

    fn main_name(&self) -> &'static str {
        if self.monitors.len() > 1 { "Main monitor" } else { "Whole screen" }
    }

    fn choose(&mut self, item: Item, id: &str) {
        match item {
            Rate => self.config.fps = if id == "auto" { None } else { id.parse().ok().or(self.config.fps) },
            Quality => {
                self.config.quality = CONSTANT.iter().find(|q| q.1 == id).map_or(0, |q| q.0);
                self.config.bitrate_mbps = QUALITIES.iter().find(|q| q.1 == id).map_or(self.config.bitrate_mbps, |q| q.0);
            }
            MicFile => self.config.apart = SEPARATE.iter().find(|s| s.1 == id).map_or(self.config.apart, |s| s.0),
            MicNoise => self.config.mic_noise = NOISES.iter().find(|n| n.1 == id).map_or(self.config.mic_noise, |n| n.0),
            StorageLimit => self.config.max_storage_gb = STORAGE_LIMITS.iter().find(|s| s.1 == id).map_or(self.config.max_storage_gb, |s| s.0),
            Resolution => {
                let all = sizes(screens::size(&self.config.monitor));
                self.config.video_size = all.into_iter().find(|s| size_name(*s) == id).unwrap_or(self.config.video_size);
            }
            Storage => self.config.drive = id == STORAGES[1],
            DiscordFormat => self.config.discord_hevc = id == DISCORD_FORMATS[1],
            Gpu => self.config.gpu = GPUS.iter().find(|g| g.1 == id).map_or(self.config.gpu, |g| g.0),
            PcSound => set_pc_sound(&mut self.config, PC_SOUNDS.iter().position(|s| *s == id).unwrap_or(0)),
            Source if config::only_window(&self.config.monitor) != (id == SOURCES[1]) => self.config.monitor = if id == SOURCES[1] { GAME } else { "" }.into(),
            Source => {}
            Monitor => self.config.monitor = id.into(),
            PcDevice => self.config.output_device = id.into(),
            _ => self.config.mic_device = id.into(),
        }
    }

    /// Moves a value one step, for the arrow keys.
    fn step(&mut self, item: Item, up: bool) {
        if item == Source {
            return self.choose(item, SOURCES[up as usize]);
        }
        if item == Monitor {
            let (all, now) = self.choices(item);
            let at = all.iter().position(|c| c.0 == now).unwrap_or(0);
            self.config.monitor = all[if up { (at + 1).min(all.len() - 1) } else { at.saturating_sub(1) }].0.clone();
            return;
        }
        let c = &mut self.config;
        let nudge = |value: u32, by: u32| if up { value + by } else { value.saturating_sub(by) };
        match item {
            Length => {
                c.replay_seconds = nudge(c.replay_seconds, 5).clamp(*config::SECONDS.start(), *config::SECONDS.end())
            }
            Bitrate => c.bitrate_mbps = nudge(c.bitrate_mbps, 1).clamp(*BITRATES.start(), *BITRATES.end()),
            Quality => (c.bitrate_mbps, c.quality) = (next(&QUALITIES.map(|q| q.0), c.bitrate_mbps, up), 0),
            Rate => match c.fps {
                Some(n) if n >= 240 && up => c.fps = None,
                None if !up => c.fps = Some(240),
                None => {}
                Some(n) => c.fps = Some(next(&[30, 50, 60, 120, 144, 240], n, up)),
            },
            Resolution => c.video_size = next(&sizes(screens::size(&c.monitor)), c.video_size, up),
            // The game's own size has nothing to stretch.
            Stretch if c.video_size.is_some() => c.stretch = !c.stretch,
            Hevc => c.hevc = !c.hevc,
            Mouse => c.mouse = !c.mouse,
            DesktopFolder => c.desktop_folder = !c.desktop_folder,
            TrimmedFolder => c.trimmed_folder = !c.trimmed_folder,
            StorageLimit => c.max_storage_gb = next(&STORAGE_LIMITS.map(|s| s.0), c.max_storage_gb, up),
            Storage => c.drive = up,
            DiscordFormat => c.discord_hevc = up,
            PcSound => {
                let at = next(&[0, 1, 2, 3], pc_sound(c), up);
                set_pc_sound(c, at);
            }
            Mic => c.mic = !c.mic,
            MicFile if c.mic => c.apart = SEPARATE[next(&[0, 1, 2], c.apart as usize, up)].0,
            MicNoise if c.mic => c.mic_noise = NOISES[next(&[0, 1, 2], c.mic_noise as usize, up)].0,
            Status if !status::APP.is_empty() => c.discord_status = !c.discord_status,
            Boost => c.boost = !c.boost,
            Gpu => c.gpu = GPUS[next(&[0, 1, 2], c.gpu as usize, up)].0,
            DiscordVolume if c.discord_heard() => {
                c.discord_volume = nudge(c.discord_volume, 5).clamp(*config::PC_VOLUMES.start(), *config::PC_VOLUMES.end())
            }
            OwnVolume => {
                c.own_volume = nudge(c.own_volume, 5).clamp(*config::OWN_VOLUMES.start(), *config::OWN_VOLUMES.end())
            }
            Startup => (c.autostart, c.autostart_on) = (!c.autostart, !c.auto_on_off),
            PcVolume if c.pc_sound => {
                c.pc_volume = nudge(c.pc_volume, 5).clamp(*config::PC_VOLUMES.start(), *config::PC_VOLUMES.end())
            }
            // A game turns it on, so it does not have to be on from the start.
            Auto => (c.auto_on_off, c.autostart_on) = (!c.auto_on_off, c.auto_on_off),
            PcDevice if c.pc_sound => c.output_device = next_device(&self.outputs, &c.output_device, up),
            MicDevice if c.mic => c.mic_device = next_device(&self.microphones, &c.mic_device, up),
            MicVolume if c.mic => {
                c.mic_volume = nudge(c.mic_volume, 5).clamp(*config::MIC_VOLUMES.start(), *config::MIC_VOLUMES.end())
            }
            _ => {}
        }
    }

    /// Sets a slider from a mouse position.
    fn slide(&mut self, item: Item, x: i32, (left, right): (i32, i32)) {
        let part = ((x - left) as f32 / (right - left) as f32).clamp(0.0, 1.0);
        let value = |r: std::ops::RangeInclusive<u32>| (*r.start() as f32 + part * (r.end() - r.start()) as f32).round() as u32;
        match item {
            Length => self.config.replay_seconds = value(config::SECONDS).next_multiple_of(5).min(*config::SECONDS.end()),
            Bitrate => self.config.bitrate_mbps = value(BITRATES),
            MicVolume if self.config.mic => self.config.mic_volume = value(config::MIC_VOLUMES) / 5 * 5,
            PcVolume if self.config.pc_sound => self.config.pc_volume = value(config::PC_VOLUMES) / 5 * 5,
            DiscordVolume if self.config.discord_heard() => self.config.discord_volume = value(config::PC_VOLUMES) / 5 * 5,
            OwnVolume => self.config.own_volume = value(config::OWN_VOLUMES) / 5 * 5,
            _ => {}
        }
    }

    /// Where the slider knob is, from 0 to 1.
    fn part(&self, item: Item) -> f32 {
        let (value, range) = match item {
            Length => (self.config.replay_seconds, config::SECONDS),
            MicVolume => (self.config.mic_volume, config::MIC_VOLUMES),
            PcVolume => (self.config.pc_volume, config::PC_VOLUMES),
            DiscordVolume => (self.config.discord_volume, config::PC_VOLUMES),
            OwnVolume => (self.config.own_volume, config::OWN_VOLUMES),
            _ => (self.config.bitrate_mbps, BITRATES),
        };
        (value - range.start()) as f32 / (range.end() - range.start()) as f32
    }

    fn label(&self, item: Item) -> String {
        let c = &self.config;
        match item {
            Length => format!("{}:{:02}", c.replay_seconds / 60, c.replay_seconds % 60),
            Bitrate => format!("{} Mbps", c.bitrate_mbps),
            PcDevice if c.output_device.is_empty() => "Windows default".into(),
            PcDevice => device_name(&self.outputs, &c.output_device),
            MicDevice if c.mic_device.is_empty() => "Windows default".into(),
            MicDevice => device_name(&self.microphones, &c.mic_device),
            Monitor if c.monitor.is_empty() => self.main_name().into(),
            Monitor if c.monitor == ACTIVE => PLAYING_ON.into(),
            Monitor if c.monitor == GAME => ANY_GAME.into(),
            Monitor => config::chosen(&c.monitor).map_or_else(|| device_name(&self.monitors, &c.monitor), |(_, name)| name.into()),
            MicFile => SEPARATE[c.apart as usize].1.into(),
            MicNoise => NOISES[c.mic_noise as usize].1.into(),
            StorageLimit => STORAGE_LIMITS.iter().find(|s| s.0 == c.max_storage_gb).map_or_else(|| format!("{} GB", c.max_storage_gb), |s| s.1.into()),
            DiscordVolume => format!("{}%", c.discord_volume),
            MicVolume => format!("{}%", c.mic_volume),
            PcVolume => format!("{}%", c.pc_volume),
            OwnVolume if c.own_volume == 0 => "Off".into(),
            OwnVolume => format!("{}%", c.own_volume),
            Quality if c.quality > 0 => CONSTANT.iter().find(|q| q.0 == c.quality).map_or(format!("Constant {}", c.quality), |q| q.1.into()),
            Quality => {
                QUALITIES.iter().find(|q| q.0 == c.bitrate_mbps).map_or("Custom", |q| q.1).into()
            }
            Rate => c.fps.map_or("Match Hz".into(), |n| format!("{n} FPS")),
            PcSound => PC_SOUNDS[pc_sound(c)].into(),
            Source => SOURCES[config::only_window(&c.monitor) as usize].into(),
            Storage => STORAGES[c.drive as usize].into(),
            DiscordFormat => DISCORD_FORMATS[c.discord_hevc as usize].into(),
            Gpu => GPUS[c.gpu as usize].1.into(),
            Resolution => size_name(c.video_size),
            SaveKey => c.save_key.text.clone(),
            RecordKey => c.record_key.text.clone(),
            OnOffKey => c.on_off_key.text.clone(),
            DiscordKey => c.discord_key.text.clone(),
            MicKey => c.mic_key.text.clone(),
            ShotKey => c.shot_key.text.clone(),
            _ => String::new(),
        }
    }
}

/// The id of the next device in the list. The first choice, without an id, is the one chosen in Windows.
fn next_device(list: &[(String, String)], current: &str, up: bool) -> String {
    let at = list.iter().position(|d| d.0 == current).map_or(0, |n| n + 1);
    let at = if up { (at + 1).min(list.len()) } else { at.saturating_sub(1) };
    if at == 0 { String::new() } else { list[at - 1].0.clone() }
}

fn device_name(list: &[(String, String)], id: &str) -> String {
    list.iter().find(|d| d.0 == id).map_or("Not plugged in", |d| &d.1).into()
}

const PLAYING_ON: &str = "Monitor I'm playing on";
const ANY_GAME: &str = "Game detected";

/// Which of the choices for the sound of the PC is set.
fn pc_sound(c: &Config) -> usize {
    match (c.pc_sound, c.game_only, c.discord_sound) {
        (false, ..) => 3,
        (_, false, _) => 0,
        (.., discord) => if discord { 1 } else { 2 },
    }
}

fn set_pc_sound(c: &mut Config, choice: usize) {
    (c.pc_sound, c.game_only, c.discord_sound) = (choice < 3, choice == 1 || choice == 2, choice == 1);
}

/// Splits "VALORANT 2026-12-28 08-36-38" into the game and a friendly time. None for a renamed clip.
fn name_and_time(name: &str, today: (i32, i32, i32)) -> Option<(&str, String)> {
    if let Some((name, _)) = name.split_once(trim::MARK) {
        // Only the day, because there is no room for more.
        return name_and_time(name, today).map(|(game, time)| (game, format!("Trimmed  {}", time.split([',']).next().unwrap().split("  ").next().unwrap())));
    }
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let mut parts = name.rsplitn(3, ' ');
    let (time, date, game) = (parts.next()?, parts.next()?, parts.next()?);
    let numbers = |s: &str| s.split('-').map(|n| n.parse::<i32>().ok()).collect::<Option<Vec<_>>>();
    let [year, month, day] = numbers(date)?[..] else { return None };
    let [hour, minute, _] = numbers(time)?[..] else { return None };
    let name = MONTHS.get(usize::try_from(month - 1).ok()?)?;
    let day = match days(today) - days((year, month, day)) {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        _ if year == today.0 => format!("{name} {day}"),
        _ => format!("{name} {day}, {year}"),
    };
    Some((game, format!("{day}  {hour:02}:{minute:02}")))
}

/// The game of a clip has a folder of its own in the folder for clips.
fn game_of(clip: &Path, folder: &Path) -> Option<String> {
    let parent = clip.strip_prefix(folder).ok()?.parent()?;
    let first = parent.components().next()?.as_os_str().to_string_lossy();
    (!first.is_empty() && !first.eq_ignore_ascii_case(trim::FOLDER)).then(|| first.into_owned())
}

/// The size of a file, counted like Windows does in its folders.
fn file_size(bytes: u64) -> String {
    let mb = bytes as f64 / 1048576.0;
    if mb >= 1000.0 { format!("{:.1} GB", mb / 1024.0) } else { format!("{} MB", mb.ceil()) }
}

/// Counts days, so two dates can be compared.
fn days((year, month, day): (i32, i32, i32)) -> i32 {
    // Years start in March here, so a leap day is the last one.
    let (y, m) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    365 * y + y / 4 - y / 100 + y / 400 + (153 * m + 2) / 5 + day
}

/// The usual sizes, and for a very wide screen also its own shape at two of them.
fn sizes((width, height): (u32, u32)) -> Vec<Option<(u32, u32)>> {
    let mut all = SIZES.to_vec();
    if width > height * 2 {
        let wide = [1080, 1440].map(|h| (width * h / height & !1, h));
        all.extend(wide.into_iter().filter(|s| s.0 <= 4096).map(Some));
        all.sort();
    }
    all
}

fn size_name(size: Option<(u32, u32)>) -> String {
    match size {
        None => "In-game".into(),
        Some((3840, 2160)) => "4K".into(),
        size @ Some((_, h)) if SIZES.contains(&size) => format!("{h}p"),
        Some((w, h)) if w > h * 2 => format!("{h}p wide"),
        Some((w, h)) => format!("{w} x {h}"),
    }
}

/// The nearest listed value above or below. Stays put at the ends.
fn next<T: PartialOrd + Copy>(list: &[T], current: T, up: bool) -> T {
    let found = if up { list.iter().find(|v| **v > current) } else { list.iter().rev().find(|v| **v < current) };
    found.copied().unwrap_or(current)
}

/// A picture of a clip, freed when it is no longer near the visible ones.
pub struct Picture(pub HBITMAP);

// A bitmap can be used from any thread, one at a time.
unsafe impl Send for Picture {}

impl Drop for Picture {
    fn drop(&mut self) {
        let _ = unsafe { DeleteObject(self.0.into()) };
    }
}

/// Clips with their pictures. None is one that is still being made.
type Pictures = Arc<Mutex<Vec<(PathBuf, Option<Picture>)>>>;

/// Windows makes the picture, the same one as in its folders.
fn picture(clip: &Path, dpi: i32) -> Result<Picture> {
    let size = SIZE { cx: PICTURE.0 * dpi / 96, cy: PICTURE.1 * dpi / 96 };
    unsafe {
        let item: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(clip), None)?;
        item.GetImage(size, SIIGBF_THUMBNAILONLY).map(Picture)
    }
}

/// A moment in a clip, like 1:05.2.
fn moment(time: i64) -> String {
    let tenths = time / 1_000_000;
    format!("{}:{:02}.{}", tenths / 600, tenths / 10 % 60, tenths % 10)
}

/// How far the user is with getting a new version.
#[derive(Clone, PartialEq)]
enum News {
    Unknown,
    Looking,
    Newest,
    Ready(Release),
    Fetching,
}

/// Whether a pixel of a box is not cut off by its round corners.
fn inside(area: &RECT, radius: i32, x: i32, y: i32) -> bool {
    // How far it is from the straight parts of the edges.
    let dx = (area.left + radius - x).max(x + 1 - area.right + radius).max(0);
    let dy = (area.top + radius - y).max(y + 1 - area.bottom + radius).max(0);
    dx * dx + dy * dy <= radius * radius
}

/// The scale, or a smaller one when the window would not fit on the screen.
fn fitting(dpi: i32, desk: &RECT) -> i32 {
    dpi.min((desk.bottom - desk.top) * 96 / HEIGHT).min((desk.right - desk.left) * 96 / WIDTH)
}

fn make_fonts(dpi: i32) -> [HFONT; 5] {
    [(16, 600, "Segoe UI"), (14, 400, "Segoe UI"), (12, 400, "Segoe UI"), (18, 600, "Segoe UI"), (16, 400, "Segoe MDL2 Assets")].map(|(size, weight, face)| {
        let mut f = LOGFONTW { lfHeight: -size * dpi / 96, lfWeight: weight, ..Default::default() };
        // ClearType gives thin icons coloured edges.
        f.lfQuality = if face == "Segoe UI" { CLEARTYPE_QUALITY } else { ANTIALIASED_QUALITY };
        for (to, from) in f.lfFaceName.iter_mut().zip(face.encode_utf16()) {
            *to = from;
        }
        unsafe { CreateFontIndirectW(&f) }
    })
}

/// Cached official game banner artwork and accent fallback behind the Crust logo while Settings is open.
struct GameBanner {
    name: String,
    exe: Option<String>,
    accent: u32,
    art_path: Option<PathBuf>,
    bitmap: Option<(i32, Picture)>,
}

impl GameBanner {
    fn new(window: HWND, name: String, exe: Option<String>, dpi: i32) -> Self {
        let icon = load_window_icon(window).or_else(|| exe.as_deref().and_then(load_exe_icon));
        let accent = icon.and_then(icon_accent).unwrap_or(ACCENT);
        if let Some(icon) = icon {
            let _ = unsafe { DestroyIcon(icon) };
        }
        let art_path = cached_banner(&name);
        let bitmap = art_path.as_deref().and_then(|p| render_faded_banner(p, dpi)).map(|pic| (dpi, pic));
        GameBanner { name, exe, accent, art_path, bitmap }
    }

    fn set_art(&mut self, path: PathBuf, dpi: i32) {
        self.bitmap = render_faded_banner(&path, dpi).map(|pic| (dpi, pic));
        self.art_path = Some(path);
    }

    fn ensure_dpi(&mut self, dpi: i32) {
        if let Some(path) = self.art_path.as_deref()
            && self.bitmap.as_ref().is_none_or(|(d, _)| *d != dpi)
        {
            self.bitmap = render_faded_banner(path, dpi).map(|pic| (dpi, pic));
        }
    }
}

/// Strips trailing version tokens like "Minecraft 1.21.4" -> "Minecraft" while preserving original casing.
fn banner_display_name(name: &str) -> String {
    let words: Vec<&str> = name.split_whitespace().collect();
    let mut end = words.len();
    while end > 1 {
        let w = words[end - 1].trim_matches(|c: char| matches!(c, '(' | ')' | '[' | ']'));
        let core = w.strip_prefix(['v', 'V']).unwrap_or(w);
        let is_version = !core.is_empty()
            && core.contains('.')
            && core.chars().next().is_some_and(|c| c.is_ascii_digit())
            && core.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
        if is_version {
            end -= 1;
        } else {
            break;
        }
    }
    words[..end].join(" ")
}

/// Normalizes a game title into a clean filename key (stripping trailing version numbers like "Minecraft 26.3").
fn banner_key(name: &str) -> String {
    banner_display_name(name)
        .to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(*c, ' ' | '-' | '_'))
        .collect::<String>()
        .trim()
        .into()
}

fn banners_dir() -> PathBuf {
    crate::app_folder().join("banners")
}

/// Checks local `<app_folder>/banners/` for an existing official or user-provided PNG or JPG banner.
fn cached_banner(name: &str) -> Option<PathBuf> {
    let dir = banners_dir();
    let exact: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(*c, ' ' | '-' | '_' | '.')).collect();
    let key = banner_key(name);
    for stem in [exact.trim(), key.as_str()] {
        if stem.is_empty() {
            continue;
        }
        for ext in ["png", "jpg", "jpeg"] {
            let p = dir.join(format!("{stem}.{ext}"));
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

fn url_encode(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Fetches an official game banner PNG or JPG once and caches it under `<app_folder>/banners/`.
fn fetch_official_banner(name: &str, exe: Option<&str>) -> Option<PathBuf> {
    if let Some(existing) = cached_banner(name) {
        return Some(existing);
    }
    let key = banner_key(name);
    if key.is_empty() {
        return None;
    }
    let file = exe
        .and_then(|p| Path::new(p).file_stem())
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let from_steam = || -> Option<Vec<u8>> {
        let query = format!("https://store.steampowered.com/api/storesearch/?term={}&l=english&cc=US", url_encode(&key));
        let json = update::download_small(&query).ok()?;
        let body = String::from_utf8_lossy(&json);
        let items = body.split_once("\"items\"").map(|(_, s)| s)?;
        let id = items.split_once("\"id\":").and_then(|(_, s)| s.trim_start().split([',', '}']).next()?.trim().parse::<u64>().ok());
        let header = id.and_then(|id| {
            update::download_small(&format!("https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/{id}/header.jpg")).ok()
        });
        header.or_else(|| update::long_field(items, "tiny_image").and_then(|u| update::download_small(&u).ok()))
    };
    let from_discord_list = || -> Option<Vec<u8>> {
        let at = status::picture(&file, name)?;
        update::download_small(&format!("https://cdn.discordapp.com/app-icons/{at}.png?size=512")).ok()
    };
    let bytes = match key.as_str() {
        "valorant" => update::download_small("https://media.valorant-api.com/maps/dd3a1cd9-41b1-50ea-3bd6-a7bb3c5978bd/splash.png").ok(),
        k if k == "minecraft" || k.starts_with("minecraft ") => update::download_small(
            "https://www.minecraft.net/content/dam/minecraftnet/games/minecraft/key-art/Homepage_Discover-our-games_MC-Vanilla-KeyArt_864x864.jpg",
        )
        .ok(),
        _ => from_steam().or_else(from_discord_list),
    }?;
    let ext = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "png"
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "jpg"
    } else {
        return None;
    };
    let dir = banners_dir();
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(format!("{key}.{ext}"));
    std::fs::write(&path, bytes).ok()?;
    Some(path)
}

/// Decodes an official banner PNG/JPG, center-crops it to the sidebar hero box, and smoothly fades it into `SIDE`.
fn render_faded_banner(path: &Path, dpi: i32) -> Option<Picture> {
    let w = ((SIDE_WIDTH - 1) * dpi / 96).max(1);
    let h = (BANNER_H * dpi / 96).max(1);
    unsafe {
        let mut src = std::ptr::null_mut();
        if GdipCreateBitmapFromFile(&HSTRING::from(path), &mut src).0 != 0 || src.is_null() {
            return None;
        }
        let (mut sw, mut sh) = (0u32, 0u32);
        let _ = GdipGetImageWidth(src as _, &mut sw);
        let _ = GdipGetImageHeight(src as _, &mut sh);
        if sw == 0 || sh == 0 {
            GdipDisposeImage(src as _);
            return None;
        }

        let dc = CreateCompatibleDC(None);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut raw = std::ptr::null_mut();
        let Ok(bitmap) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut raw, None, 0) else {
            let _ = DeleteDC(dc);
            GdipDisposeImage(src as _);
            return None;
        };

        const PREMULTIPLIED: i32 = 0xE200B;
        let (mut dst_img, mut gfx) = (std::ptr::null_mut(), std::ptr::null_mut());
        GdipCreateBitmapFromScan0(w, h, w * 4, PREMULTIPLIED, Some(raw as _), &mut dst_img);
        GdipGetImageGraphicsContext(dst_img as _, &mut gfx);
        GdipSetInterpolationMode(gfx, InterpolationModeHighQualityBicubic);
        let scale = (w as f32 / sw as f32).max(h as f32 / sh as f32);
        let crop_w = ((w as f32 / scale).round() as i32).clamp(1, sw as i32);
        let crop_h = ((h as f32 / scale).round() as i32).clamp(1, sh as i32);
        let crop_x = (sw as i32 - crop_w) / 2;
        let crop_y = (sh as i32 - crop_h) / 2;
        let _ = GdipDrawImageRectRectI(gfx, src as _, 0, 0, w, h, crop_x, crop_y, crop_w, crop_h, UnitPixel, std::ptr::null(), 0, std::ptr::null_mut());
        GdipDeleteGraphics(gfx);
        GdipDisposeImage(dst_img as _);
        GdipDisposeImage(src as _);
        let _ = DeleteDC(dc);

        let pixels = std::slice::from_raw_parts_mut(raw as *mut u32, (w * h) as usize);
        let (sr, sg, sb) = (((SIDE >> 16) & 0xFF) as f32, ((SIDE >> 8) & 0xFF) as f32, (SIDE & 0xFF) as f32);
        for y in 0..h as usize {
            let t = y as f32 / (h.max(2) - 1) as f32;
            let fade = if t < 0.25 {
                0.42 + (t / 0.25) * 0.14
            } else {
                let u = ((t - 0.25) / 0.75).clamp(0.0, 1.0);
                let ease = 1.0 - u * u * (3.0 - 2.0 * u);
                0.56 * ease
            };
            let inv = 1.0 - fade;
            let row = &mut pixels[y * w as usize..(y + 1) * w as usize];
            for px in row {
                let r = ((*px >> 16) & 0xFF) as f32 * fade + sr * inv;
                let g = ((*px >> 8) & 0xFF) as f32 * fade + sg * inv;
                let b = (*px & 0xFF) as f32 * fade + sb * inv;
                *px = 0xFF000000 | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32);
            }
        }
        Some(Picture(bitmap))
    }
}

fn load_window_icon(window: HWND) -> Option<HICON> {
    if window.is_invalid() {
        return None;
    }
    unsafe {
        let mut raw = 0usize;
        for kind in [ICON_BIG as usize, ICON_SMALL2 as usize, ICON_SMALL as usize] {
            if SendMessageTimeoutW(window, WM_GETICON, WPARAM(kind), LPARAM(0), SMTO_ABORTIFHUNG, 50, Some(&mut raw)).0 != 0
                && raw != 0
                && let Ok(copy) = CopyIcon(HICON(raw as _))
            {
                return Some(copy);
            }
        }
        for idx in [GCLP_HICON, GCLP_HICONSM] {
            let h = GetClassLongPtrW(window, idx);
            if h != 0
                && let Ok(copy) = CopyIcon(HICON(h as _))
            {
                return Some(copy);
            }
        }
    }
    None
}

fn load_exe_icon(path: &str) -> Option<HICON> {
    unsafe {
        let mut info = SHFILEINFOW::default();
        let res = SHGetFileInfoW(
            &HSTRING::from(path),
            windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL,
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        );
        (res != 0 && !info.hIcon.is_invalid()).then_some(info.hIcon)
    }
}

fn icon_accent(icon: HICON) -> Option<u32> {
    unsafe {
        let mut info = ICONINFO::default();
        GetIconInfo(icon, &mut info).ok()?;
        let (mask, color) = (info.hbmMask, info.hbmColor);
        let result = (!color.is_invalid()).then(|| {
            let mut bmp = BITMAP::default();
            if GetObjectW(color.into(), size_of::<BITMAP>() as i32, Some(&mut bmp as *mut _ as _)) == 0
                || bmp.bmWidth <= 0
                || bmp.bmHeight <= 0
            {
                return None;
            }
            let count = (bmp.bmWidth * bmp.bmHeight) as usize;
            let mut pixels = vec![0u32; count];
            let mut bi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: bmp.bmWidth,
                    biHeight: -bmp.bmHeight,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let dc = GetDC(None);
            let rows = GetDIBits(dc, color, 0, bmp.bmHeight as u32, Some(pixels.as_mut_ptr() as _), &mut bi, DIB_RGB_COLORS);
            ReleaseDC(None, dc);
            if rows != bmp.bmHeight {
                return None;
            }
            let (mut sr, mut sg, mut sb, mut sw) = (0u64, 0u64, 0u64, 0u64);
            for p in pixels {
                let (a, r, g, b) = ((p >> 24) & 0xFF, (p >> 16) & 0xFF, (p >> 8) & 0xFF, p & 0xFF);
                if a < 128 {
                    continue;
                }
                let max = r.max(g).max(b);
                let min = r.min(g).min(b);
                let sat = max - min;
                if max < 40 || sat < 28 {
                    continue;
                }
                let w = sat as u64;
                sr += r as u64 * w;
                sg += g as u64 * w;
                sb += b as u64 * w;
                sw += w;
            }
            (sw > 0).then(|| ((sr / sw) as u32) << 16 | ((sg / sw) as u32) << 8 | ((sb / sw) as u32))
        });
        if !mask.is_invalid() {
            let _ = DeleteObject(mask.into());
        }
        if !color.is_invalid() {
            let _ = DeleteObject(color.into());
        }
        result.flatten()
    }
}

fn blend_rgb(base: u32, tint: u32, pct: u32) -> u32 {
    let mix = |shift: u32| {
        let a = (base >> shift) & 0xFF;
        let b = (tint >> shift) & 0xFF;
        ((a * (100 - pct) + b * pct) / 100).min(255)
    };
    mix(16) << 16 | mix(8) << 8 | mix(0)
}

/// How far closing other recorders is.
#[derive(Clone, Copy, PartialEq, Default)]
enum Closing {
    #[default]
    No,
    Asked,
    /// Those that only hid were ended.
    Ended,
    /// OBS is still open. It stays open to ask about a recording or stream.
    ObsStays,
    /// OBS was ended too.
    ObsEnded,
}

struct Form {
    window: HWND,
    /// The size of the video while the user types it.
    typed: RefCell<Option<String>>,
    /// The scale of the monitor it is on.
    dpi: Cell<i32>,
    /// The size in pixels.
    size: Cell<(i32, i32)>,
    scroll: Cell<i32>,
    /// What the mouse is on.
    hover: Cell<Option<Item>>,
    /// The setting whose name the mouse is on, and whether it has been there long enough to explain it.
    resting: Cell<(Option<Item>, bool)>,
    gdi_plus: usize,
    /// The blur behind the window shows through its background.
    glass: bool,
    fonts: Cell<[HFONT; 5]>,
    /// The group that is open.
    page: Cell<usize>,
    file: PathBuf,
    /// What is saved now.
    original: RefCell<Config>,
    draft: RefCell<Draft>,
    /// Shown in red at the bottom.
    error: RefCell<String>,
    focus: Cell<Option<Item>>,
    /// The focus outline shows only for people using the keyboard.
    keyboard: Cell<bool>,
    dragging: Cell<Option<Item>>,
    /// The hotkey box waiting for a key press.
    listening: Cell<Option<Item>>,
    /// The newest clips, looked up when their page is opened.
    clips: RefCell<Vec<PathBuf>>,
    pictures: Pictures,
    /// The clip that is being cut shorter.
    trim: RefCell<Option<Trimmer>>,
    /// New clip filename while renaming inside the clip editor.
    renaming: RefCell<Option<String>>,
    /// How far beside the end of the clip the mouse took it.
    grab: Cell<i32>,
    /// The clip whose delete button was clicked once.
    deleting: Cell<Option<usize>>,
    /// The clips that are chosen, while several are.
    chosen: RefCell<Option<Vec<PathBuf>>>,
    /// Delete was pressed once for them.
    sure: Cell<bool>,
    /// How big every clip is, in bytes.
    clip_sizes: RefCell<Vec<u64>>,
    /// The games that have clips, and the one whose clips are shown. Empty for all of them.
    games: RefCell<Vec<String>>,
    game: RefCell<String>,
    /// Live search query and sort order (0 = Newest, 1 = Oldest, 2 = Largest) for Clips and Screenshots.
    clip_search: RefCell<String>,
    searching: Cell<bool>,
    clip_sort: Cell<usize>,
    /// Whether the recorded monitor shows HDR.
    hdr: Cell<bool>,
    /// Which clips have a Discord copy.
    copies: RefCell<Vec<bool>>,
    others: RefCell<Others>,
    closing: Cell<Closing>,
    /// Live clipping state shown in the sidebar banner behind the Crust logo while Settings is open.
    live_state: Cell<(bool, bool)>,
    active_game: RefCell<Option<GameBanner>>,
    /// Background-fetched official banner path `(game_name, path)` ready to load on the UI thread.
    fetched_banner: Arc<Mutex<Option<(String, Option<PathBuf>)>>>,
    /// Live microphone level meter active only while on the Audio page with Mic enabled.
    mic_meter: RefCell<Option<crate::audio::MicMeter>>,
    /// Changed by the thread that downloads, with what went wrong.
    news: Arc<Mutex<(News, String)>>,
    on_active: Box<dyn Fn(bool)>,
    on_done: Box<dyn Fn(bool)>,
}

thread_local! {
    // Shared out as Rc, because the folder picker delivers more messages to this window while open.
    static FORM: RefCell<Option<Rc<Form>>> = const { RefCell::new(None) };
}

fn form() -> Option<Rc<Form>> {
    FORM.with_borrow(|f| f.clone())
}

/// Shows the window. `on_active` tells whether the user is in it, and `on_done` is called with
/// true when new settings were saved, and with false when the window closed.
pub fn open(
    file: &Path,
    config: &Config,
    on_active: impl Fn(bool) + 'static,
    on_done: impl Fn(bool) + 'static,
) -> Result<()> {
    if let Some(f) = form() {
        unsafe {
            if IsIconic(f.window).as_bool() {
                let _ = ShowWindow(f.window, SW_RESTORE);
            }
            let _ = SetForegroundWindow(f.window);
        }
        return Ok(());
    }
    unsafe {
        // Shrinks to fit between the taskbar and the top of a small laptop screen.
        let mut desk = RECT::default();
        let flags = SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0);
        SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut desk as *mut _ as _), flags)?;
        let dpi = fitting(screens::dpi(screens::main()), &desk);
        // From the file, because the size may have changed since the app read it.
        let size = config::load(file, false).map_or((WIDTH as u32, HEIGHT as u32), |c| c.window_size);
        let width = (size.0.min(9999) as i32 * dpi / 96).clamp(MIN.0 * dpi / 96, desk.right - desk.left);
        let height = (size.1.min(9999) as i32 * dpi / 96).clamp(MIN.1 * dpi / 96, desk.bottom - desk.top);
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        // Fails harmlessly when it is already registered.
        RegisterClassW(&WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(on_message),
            hInstance: instance,
            hIcon: LoadIconW(Some(instance), windows::core::PCWSTR(1 as _))?,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: w!("CrustSettings"),
            ..Default::default()
        });
        let window = CreateWindowExW(
            WS_EX_APPWINDOW,
            w!("CrustSettings"),
            w!("Crust settings"),
            // Windows only resizes a window with a thick frame. WM_NCCALCSIZE hides the frame.
            WS_POPUP | WS_SYSMENU | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX,
            (desk.left + desk.right - width) / 2,
            (desk.top + desk.bottom - height) / 2,
            width,
            height,
            None,
            None,
            Some(instance),
            None,
        )?;
        let glass = crate::glass::enable(window);

        let mut gdi_plus = 0;
        let input = GdiplusStartupInput { GdiplusVersion: 1, ..Default::default() };
        GdiplusStartup(&mut gdi_plus, &input, std::ptr::null_mut());

        FORM.set(Some(Rc::new(Form {
            window,
            dpi: Cell::new(dpi),
            size: Cell::new((width, height)),
            scroll: Cell::new(0),
            hover: Cell::new(None),
            resting: Cell::default(),
            gdi_plus,
            glass,
            fonts: Cell::new(make_fonts(dpi)),
            page: Cell::new(RECORDING),
            file: file.into(),
            original: RefCell::new(config.clone()),
            draft: RefCell::new(Draft::new(config)),
            error: RefCell::default(),
            focus: Cell::new(None),
            keyboard: Cell::new(false),
            dragging: Cell::new(None),
            typed: RefCell::new(None),
            listening: Cell::new(None),
            clips: RefCell::default(),
            pictures: Pictures::default(),
            trim: RefCell::default(),
            renaming: RefCell::default(),
            grab: Cell::new(0),
            deleting: Cell::new(None),
            chosen: RefCell::default(),
            sure: Cell::new(false),
            clip_sizes: RefCell::default(),
            games: RefCell::default(),
            game: RefCell::default(),
            clip_search: RefCell::default(),
            searching: Cell::new(false),
            clip_sort: Cell::new(0),
            hdr: Cell::default(),
            copies: RefCell::new(Vec::new()),
            others: RefCell::default(),
            closing: Cell::default(),
            live_state: Cell::new((false, false)),
            active_game: RefCell::new(None),
            fetched_banner: Arc::new(Mutex::new(None)),
            mic_meter: RefCell::default(),
            news: Arc::new(Mutex::new((News::Unknown, String::new()))),
            on_active: Box::new(on_active),
            on_done: Box::new(on_done),
        })));
        if let Some(f) = form() {
            f.look_for_monitors();
            f.refresh_live();
        }
        let _ = SetTimer(Some(window), LIVE, 1500, None);
        let _ = ShowWindow(window, SW_SHOW);
        let _ = SetForegroundWindow(window);
    }
    Ok(())
}

/// Goes to the update button and looks for the new version, when the window is open.
pub fn show_update() {
    if let Some(f) = form() {
        f.page.set(APP);
        f.look_for_others();
        // A version that was found already waits for the user's click.
        if !matches!(f.news.lock().unwrap().0, News::Ready(_)) {
            f.update();
        }
        f.redraw();
    }
}

/// Whether the user is in the settings.
pub fn is_active() -> bool {
    form().is_some_and(|f| f.window == unsafe { GetForegroundWindow() })
}

fn color(rgb: u32) -> COLORREF {
    COLORREF((rgb & 0xFF) << 16 | rgb & 0xFF00 | rgb >> 16)
}

const CENTER: DRAW_TEXT_FORMAT = DRAW_TEXT_FORMAT(DT_CENTER.0 | DT_VCENTER.0 | DT_SINGLELINE.0);

/// Draws one frame of the window.
struct Painter<'a> {
    form: &'a Form,
    at: Layout,
    dc: HDC,
    graphics: *mut GpGraphics,
}

impl Painter<'_> {
    fn px(&self, n: i32) -> i32 {
        n * self.form.dpi.get() / 96
    }

    fn fill(&self, [l, t, r, b]: [i32; 4], rgb: u32) {
        let rect = RECT { left: self.px(l), top: self.px(t), right: self.px(r), bottom: self.px(b) };
        unsafe {
            let brush = CreateSolidBrush(color(rgb));
            FillRect(self.dc, &rect, brush);
            let _ = DeleteObject(brush.into());
        }
    }

    /// The outline of a box with round corners.
    fn round_path(&self, [l, t, r, b]: [i32; 4], radius: i32) -> *mut GpPath {
        let [l, t, r, b] = [l, t, r, b].map(|n| self.px(n) as f32);
        let d = (self.px(radius) * 2) as f32;
        let mut path = std::ptr::null_mut();
        unsafe {
            GdipCreatePath(FillModeAlternate, &mut path);
            for (x, y, start) in [(l, t, 180.0), (r - d, t, 270.0), (r - d, b - d, 0.0), (l, b - d, 90.0)] {
                GdipAddPathArc(path, x, y, d, d, start, 90.0);
            }
            GdipClosePathFigure(path);
        }
        path
    }

    /// A box with round corners, filled or as an outline.
    fn round(&self, area: [i32; 4], radius: i32, rgb: u32, filled: bool) {
        let path = self.round_path(area, radius);
        unsafe {
            if filled {
                let mut brush = std::ptr::null_mut();
                GdipCreateSolidFill(0xFF000000 | rgb, &mut brush);
                GdipFillPath(self.graphics, brush as _, path);
                GdipDeleteBrush(brush as _);
            } else {
                let mut pen = std::ptr::null_mut();
                GdipCreatePen1(0xFF000000 | rgb, 1.6 * self.form.dpi.get() as f32 / 96.0, UnitPixel, &mut pen);
                GdipDrawPath(self.graphics, pen, path);
                GdipDeletePen(pen);
            }
            GdipDeletePath(path);
        }
    }

    /// A box with round corners, filled from one color at its left to another at its right.
    fn soft(&self, area @ [l, _, r, _]: [i32; 4], radius: i32, (left, right): (u32, u32)) {
        // A bit wider than the box, or its first column gets the last color.
        let [from, to] = [self.px(l) - 1, self.px(r) + 1].map(|x| PointF { X: x as f32, Y: 0.0 });
        let path = self.round_path(area, radius);
        unsafe {
            let mut brush = std::ptr::null_mut();
            GdipCreateLineBrush(&from, &to, 0xFF000000 | left, 0xFF000000 | right, WrapModeTileFlipXY, &mut brush);
            GdipFillPath(self.graphics, brush as _, path);
            GdipDeleteBrush(brush as _);
            GdipDeletePath(path);
        }
    }

    fn text(&self, text: &str, [l, t, r, b]: [i32; 4], font: usize, rgb: u32, format: DRAW_TEXT_FORMAT) {
        let mut rect = RECT { left: self.px(l), top: self.px(t), right: self.px(r), bottom: self.px(b) };
        let mut text: Vec<u16> = text.encode_utf16().collect();
        // Only a part of the window may be drawn again.
        if text.is_empty() || !unsafe { RectVisible(self.dc, &rect) }.as_bool() {
            return;
        }
        unsafe {
            if self.form.glass && font != ICON {
                return crate::glass::text(self.dc, self.form.fonts.get()[font], &mut text, rect, (rgb, rgb), format | DT_NOPREFIX);
            }
            SelectObject(self.dc, self.form.fonts.get()[font].into());
            SetTextColor(self.dc, color(rgb));
            DrawTextW(self.dc, &mut text, &mut rect, format | DT_NOPREFIX);
        }
    }

    /// Smooth filled circle.
    fn circle(&self, x: i32, y: i32, radius: i32, rgb: u32) {
        let (x, y, r) = (self.px(x) as f32, self.px(y) as f32, self.px(radius) as f32);
        unsafe {
            let mut brush = std::ptr::null_mut();
            GdipCreateSolidFill(0xFF000000 | rgb, &mut brush);
            GdipFillEllipse(self.graphics, brush as _, x - r, y - r, r * 2.0, r * 2.0);
            GdipDeleteBrush(brush as _);
        }
    }

    /// Smooth connected lines.
    fn lines(&self, points: &[(i32, i32)], rgb: u32) {
        unsafe {
            let mut pen = std::ptr::null_mut();
            GdipCreatePen1(0xFF000000 | rgb, 1.6 * self.form.dpi.get() as f32 / 96.0, UnitPixel, &mut pen);
            for p in points.windows(2) {
                let [a, b] = [p[0], p[1]].map(|(x, y)| (self.px(x) as f32, self.px(y) as f32));
                GdipDrawLine(self.graphics, pen, a.0, a.1, b.0, b.1);
            }
            GdipDeletePen(pen);
        }
    }

    /// The logo and the name, with "rust" in the colors of the logo.
    fn title(&self) {
        const LOGO: i32 = 24;
        const START: i32 = 20;
        let left = START + LOGO + 8;
        self.text("C", [left, 0, 300, HEADER_HEIGHT], TITLE, TEXT, DT_VCENTER | DT_SINGLELINE);
        unsafe {
            if let Ok(icon) = crate::load_icon(5, self.px(LOGO)) {
                let (x, y, size) = (self.px(START), self.px((HEADER_HEIGHT - LOGO) / 2), self.px(LOGO));
                let _ = DrawIconEx(self.dc, x, y, icon, size, size, 0, None, DI_NORMAL);
                let _ = DestroyIcon(icon);
            }
            SelectObject(self.dc, self.form.fonts.get()[TITLE].into());
            let mut wide = [0; 2].map(|_| SIZE::default());
            let _ = GetTextExtentPoint32W(self.dc, &[b'C' as u16], &mut wide[0]);
            let mut rust = "rust".encode_utf16().collect::<Vec<_>>();
            let _ = GetTextExtentPoint32W(self.dc, &rust, &mut wide[1]);
            let from = self.px(left) + wide[0].cx;
            let area = RECT { left: from, top: 0, right: from + wide[1].cx + 1, bottom: self.px(HEADER_HEIGHT) };
            crate::glass::text(self.dc, self.form.fonts.get()[TITLE], &mut rust, area, (0xFFC04D, 0xE8401C), DT_VCENTER | DT_SINGLELINE);
        }
    }

    fn hover(&self, item: Item) -> bool {
        self.form.hover.get() == Some(item)
    }

    fn name(&self, item: Item, name: &str, rgb: u32) {
        self.text(name, self.at.name_area(item), PLAIN, rgb, DT_VCENTER | DT_SINGLELINE);
    }

    /// A name and value with a slider under them, and maybe a small note with its color in between.
    fn slider(&self, item: Item, name: &str, draft: &Draft, note: Option<(&str, u32)>) {
        let [l, t, r, b] = self.at.area(item);
        let usable = match item {
            MicVolume => draft.config.mic,
            PcVolume => draft.config.pc_sound,
            DiscordVolume => draft.config.discord_heard(),
            _ => true,
        };
        let (rgb, knob_rgb) = if usable { (TEXT, WHITE) } else { (DIM, DIM) };
        let name_area @ [_, top, ..] = self.at.name_area(item);
        self.text(name, name_area, PLAIN, rgb, DT_LEFT);
        self.text(&draft.label(item), [r - 80, top, r, top + 20], PLAIN, rgb, DT_RIGHT);
        if let Some((note, rgb)) = note {
            self.text(note, [l, top + 20, r, top + 38], SMALL, rgb, DT_SINGLELINE | DT_END_ELLIPSIS);
        }
        let y = (t + b) / 2;
        let (left, right) = self.at.track(item);
        let knob = left + (draft.part(item) * (right - left) as f32) as i32;
        self.fill([l, y - 1, r, y + 2], TRACK);
        if usable {
            self.soft([l, y - 1, knob, y + 2], 1, SOFT);
        }
        self.circle(knob, y, 7, knob_rgb);
    }

    fn group_title(&self, title: &str, top: i32) {
        self.text(title, [LEFT + 2, top - 24, self.at.right(), top - 4], SMALL, DIM, DT_VCENTER | DT_SINGLELINE);
    }

    /// Opens a list of choices.
    fn dropdown(&self, item: Item, name: &str, usable: bool, draft: &Draft) {
        self.name(item, name, if usable { TEXT } else { DIM });
        self.dropdown_value(item, &draft.label(item), usable);
    }

    fn dropdown_value(&self, item: Item, value: &str, usable: bool) {
        let [l, t, r, b] = self.at.area(item);
        if let (Resolution, Some(typed)) = (item, &*self.form.typed.borrow()) {
            self.round([l, t + 1, r, b - 1], 6, ACCENT, false);
            let (text, rgb) = if typed.is_empty() { ("like 1440x1080".into(), DIM) } else { (format!("{typed}|"), WHITE) };
            return self.text(&text, [l, t, r - 8, b], PLAIN, rgb, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
        }
        let hover = usable && self.hover(item);
        let box_area = [l, t + 1, r, b - 1];
        if hover {
            self.round(box_area, 6, SELECTED, true);
        }
        self.round(box_area, 6, if !usable { LINE } else if hover { DIM } else { TRACK }, false);
        let rgb = if !usable { DIM } else if hover { WHITE } else { TEXT };
        self.text(value, [l + 10, t, r - 24, b], PLAIN, rgb, DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        let y = (t + b) / 2;
        self.lines(&[(r - 16, y - 2), (r - 12, y + 2), (r - 8, y - 2)], if !usable { TRACK } else if hover { WHITE } else { DIM });
    }

    fn switch(&self, item: Item, name: &str, usable: bool, on: bool) {
        let [l, t, r, b] = self.at.area(item);
        self.name(item, name, if usable { TEXT } else { DIM });
        let y = (t + b) / 2;
        if on {
            self.soft([l, y - 9, r, y + 9], 9, SOFT);
        } else {
            self.round([l, y - 9, r, y + 9], 9, TRACK, true);
        }
        self.circle(if on { r - 9 } else { l + 9 }, y, 6, if !usable { BACK } else if on { 0xFFFFFF } else { DIM });
    }

    /// A folder, or a button with a hotkey or what it does.
    fn link(&self, item: Item, name: &str, value: &str) {
        self.name(item, name, TEXT);
        let listening = self.form.listening.get() == Some(item);
        let is_key = matches!(item, SaveKey | RecordKey | OnOffKey | DiscordKey | MicKey | ShotKey);
        let (value, rgb) = match () {
            _ if listening => ("Press the new keys", DIM),
            // People thought that the keys were fixed.
            _ if is_key && self.hover(item) => ("Click to change", ACCENT),
            _ => (value, TEXT),
        };
        if item == Browse {
            self.text(value, self.at.area(item), PLAIN, if self.hover(item) { WHITE } else { ACCENT }, DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_PATH_ELLIPSIS);
        } else {
            let [l, t, r, b] = self.at.area(item);
            self.round([l, t + 1, r, b - 1], 6, if listening { ACCENT } else if self.hover(item) { DIM } else { TRACK }, false);
            self.text(value, self.at.area(item), PLAIN, rgb, CENTER);
        }
    }

    /// The button that quits other recorders. The note at its name tells which one runs.
    fn recorders(&self) {
        const NAME: &str = "Maximum performance";
        let button = match self.form.closing.get() {
            Closing::No => "Optimize",
            Closing::ObsStays => "Quit OBS anyway",
            _ => "Closing...",
        };
        if *self.form.others.borrow() != Others::Nobody {
            return self.link(Recorders, NAME, button);
        }
        self.name(Recorders, NAME, TEXT);
        let area @ [l, t, r, b] = self.at.area(Recorders);
        self.round([l, t + 1, r, b - 1], 6, TRACK, false);
        self.text("Optimized", area, PLAIN, DIM, CENTER);
    }

    /// This version, and what can be done to get a newer one.
    fn update(&self) {
        self.name(Update, &format!("Version {}", update::VERSION), TEXT);
        let (news, problem) = self.form.news.lock().unwrap().clone();
        let (text, usable) = match &news {
            News::Unknown => ("Check for updates".into(), true),
            News::Looking => ("Checking...".into(), false),
            News::Newest => ("This is the newest".into(), false),
            News::Ready(r) => (format!("Update to {}", r.version), true),
            News::Fetching => ("Updating...".into(), false),
        };
        let area @ [l, t, r, b] = self.at.area(Update);
        let (hover, button) = (usable && self.hover(Update), [l, t + 1, r, b - 1]);
        if matches!(news, News::Ready(_)) {
            self.soft(button, 6, if hover { BRIGHT } else { SOFT });
            self.text(&text, area, PLAIN, WHITE, CENTER);
        } else {
            self.round(button, 6, if hover { DIM } else { TRACK }, false);
            self.text(&text, area, PLAIN, if usable { TEXT } else { DIM }, CENTER);
        }
        let (note, rgb) = match news {
            _ if !problem.is_empty() => (problem, ERROR),
            News::Ready(_) => (format!("Updating {CLEARS}"), DIM),
            _ => return,
        };
        self.text(&note, [LEFT + 2, t + 40, r, t + 76], SMALL, rgb, DT_WORDBREAK | DT_END_ELLIPSIS);
    }

    /// The picture of a clip, or an empty box until there is one.
    fn picture(&self, clip: &Path, area: [i32; 4]) {
        self.round(area, 7, SELECTED, true);
        let pictures = self.form.pictures.lock().unwrap();
        if let Some((_, Some(picture))) = pictures.iter().find(|p| p.0 == clip) {
            // What does not fit is cut off at both sides, because not every video is 16:9.
            self.image(picture, area);
        }
    }

    /// A whole picture in a box with round corners. In a big window this takes 5 ms and `image` 58, too slow while dragging.
    fn still(&self, picture: &Picture, area: [i32; 4]) {
        let [l, t, r, b] = area.map(|n| self.px(n));
        unsafe {
            let mut size = BITMAP::default();
            GetObjectW(picture.0.into(), size_of::<BITMAP>() as i32, Some(&mut size as *mut _ as _));
            let scale = ((r - l) as f32 / size.bmWidth as f32).min((b - t) as f32 / size.bmHeight as f32);
            let [width, height] = [size.bmWidth, size.bmHeight].map(|n| (n as f32 * scale).round() as i32);
            let round = CreateRoundRectRgn(l, t, r + 1, b + 1, self.px(14), self.px(14));
            let from = CreateCompatibleDC(Some(self.dc));
            let old = SelectObject(from, picture.0.into());
            let before = SaveDC(self.dc);
            ExtSelectClipRgn(self.dc, Some(round), RGN_AND);
            SetStretchBltMode(self.dc, HALFTONE);
            let _ = StretchBlt(self.dc, (l + r - width) / 2, (t + b - height) / 2, width, height, Some(from), 0, 0, size.bmWidth, size.bmHeight, SRCCOPY);
            let _ = RestoreDC(self.dc, before);
            SelectObject(from, old);
            let _ = DeleteDC(from);
            let _ = DeleteObject(round.into());
        }
    }

    /// A picture that fills a box with round corners.
    fn image(&self, picture: &Picture, area: [i32; 4]) {
        unsafe {
            let mut size = BITMAP::default();
            GetObjectW(picture.0.into(), size_of::<BITMAP>() as i32, Some(&mut size as *mut _ as _));
            let [l, t, r, b] = area.map(|n| self.px(n) as f32);
            let (width, height) = (size.bmWidth as f32, size.bmHeight as f32);
            let scale = ((r - l) / width).max((b - t) / height);
            let (x, y) = (l + (r - l - width * scale) / 2.0, t + (b - t - height * scale) / 2.0);
            // Made smaller by GDI first, because GDI+ takes much longer for it.
            let (x, y) = (x.floor(), y.floor());
            let (wide, high) = ((width * scale).ceil() as i32 + 1, (height * scale).ceil() as i32 + 1);
            let (from, to) = (CreateCompatibleDC(Some(self.dc)), CreateCompatibleDC(Some(self.dc)));
            let small = CreateCompatibleBitmap(self.dc, wide, high);
            let old = (SelectObject(from, picture.0.into()), SelectObject(to, small.into()));
            SetStretchBltMode(to, HALFTONE);
            let _ = StretchBlt(to, 0, 0, wide, high, Some(from), 0, 0, size.bmWidth, size.bmHeight, SRCCOPY);
            SelectObject(from, old.0);
            SelectObject(to, old.1);
            let _ = DeleteDC(from);
            let _ = DeleteDC(to);
            let (mut image, mut brush) = (std::ptr::null_mut(), std::ptr::null_mut());
            GdipCreateBitmapFromHBITMAP(small, HPALETTE::default(), &mut image);
            GdipCreateTexture(image as _, WrapModeClamp, &mut brush);
            GdipTranslateTextureTransform(brush, x, y, MatrixOrderPrepend);
            let path = self.round_path(area, 7);
            GdipSetInterpolationMode(self.graphics, InterpolationModeNearestNeighbor);
            GdipFillPath(self.graphics, brush as _, path);
            GdipSetInterpolationMode(self.graphics, InterpolationModeHighQualityBicubic);
            let _ = DeleteObject(small.into());
            GdipDeletePath(path);
            GdipDeleteBrush(brush as _);
            GdipDisposeImage(image as _);
        }
    }

    /// Lightweight clip editor: info strip, preview, transport bar, timeline ruler,
    /// audio waveforms with live volume/mute controls, and quick actions.
    fn trimming(&self, trimmer: &Trimmer) {
        let area @ [l, t, r, b] = self.at.trim_box();
        let view = trimmer.view.lock().unwrap();
        let line = DT_VCENTER | DT_SINGLELINE;

        // Top clip switcher arrows (< >) in header.
        let clips = self.form.clips.borrow();
        let pos = clips.iter().position(|c| *c == trimmer.clip);
        for (item, enabled, pts) in [
            (TrimPrev, pos.is_some_and(|i| i > 0), [(16, 10), (11, 14), (16, 18)]),
            (TrimNext, pos.is_some_and(|i| i + 1 < clips.len()), [(12, 10), (17, 14), (12, 18)]),
        ] {
            let [bl, bt, br, bb] = self.at.area(item);
            if enabled && self.hover(item) {
                self.round([bl, bt, br, bb], 6, SELECTED, true);
            }
            let rgb = if !enabled { TRACK } else if self.hover(item) { WHITE } else { DIM };
            self.lines(&pts.map(|(dx, dy)| (bl + dx, bt + dy)), rgb);
        }
        drop(clips);

        // Top metadata & rename strip (y = 56..78).
        let reveal = self.at.area(TrimReveal);
        if let Some(typed) = &*self.form.renaming.borrow() {
            self.round([l, 55, reveal[0] - 8, 79], 6, GROUP, true);
            self.round([l, 55, reveal[0] - 8, 79], 6, ACCENT, false);
            let shown = if typed.is_empty() { "Enter new clip name...".into() } else { format!("{typed}|") };
            self.text(&shown, [l + 8, 55, reveal[0] - 14, 79], SMALL, if typed.is_empty() { DIM } else { WHITE }, line);
        } else {
            let stem = trimmer.clip.file_stem().unwrap_or_default().to_string_lossy();
            let qual = if view.height > 0 { format!("{}p, {} FPS  \u{00B7}  ", view.height, view.fps) } else { String::new() };
            let meta = format!("{qual}{}  \u{00B7}  {stem}", file_size(trimmer.bytes));
            self.text(&meta, [l, 56, reveal[0] - 8, 78], SMALL, DIM, line | DT_END_ELLIPSIS);
        }
        self.text("Show in folder", reveal, SMALL, if self.hover(TrimReveal) { WHITE } else { ACCENT }, line | DT_RIGHT);

        // Video preview box.
        self.round(area, 7, SIDE, true);
        if let Some(picture) = &view.picture {
            self.still(picture, area);
            if !view.playing && view.video.is_none() && !view.held && !view.unplayable {
                self.play_sign((l + r) / 2, (t + b) / 2, self.hover(TrimPlay));
            }
        } else {
            let text = match () {
                _ if view.failed => "This clip can't be opened. It may still be recording.",
                _ if view.blind && !crate::encoder::opens_hevc() => "Windows can't show HEVC videos on this PC, but you can trim it.",
                _ if view.blind => "Windows can't show this video, but you can trim it.",
                _ => "Opening the clip",
            };
            self.text(text, [l + INSET, t, r - INSET, b], PLAIN, DIM, CENTER);
        }

        let usable = view.length > trim::SHORTEST;
        let (tl, tr) = self.at.cut_bounds();
        let (from, to) = (self.at.cut_at(self.at.cut.0), self.at.cut_at(self.at.cut.1));

        // Transport bar (y = b + 10 .. b + 38): time readout, [-5s] [Play] [+5s], estimated size.
        if usable {
            let cur = view.at.unwrap_or(view.start);
            let sel = view.stop - view.start;
            let est = file_size((trimmer.bytes as f64 * sel as f64 / view.length as f64) as u64);
            self.text(&format!("{} / {}", moment(cur), moment(sel)), [l, b + 10, l + 114, b + 38], SMALL, TEXT, line);
            self.text(&format!("about {est}"), [r - 116, b + 10, r, b + 38], SMALL, DIM, line | DT_RIGHT);
        }
        for (item, label) in [(TrimBack5, "-5s"), (TrimToggle, if view.playing { "||" } else { "\u{25B6}" }), (TrimFwd5, "+5s")] {
            let a = self.at.area(item);
            let bg = if self.hover(item) { TRACK } else { GROUP };
            self.round(a, 6, bg, true);
            self.round(a, 6, LINE, false);
            self.text(label, a, SMALL, if self.hover(item) { WHITE } else { TEXT }, CENTER);
        }

        // Timeline card (y = b + 46 .. b + 162).
        self.round([l, b + 46, r, b + 162], 8, GROUP, true);
        self.round([l, b + 46, r, b + 162], 8, LINE, false);
        self.fill([tl - 4, b + 47, tl - 3, b + 161], LINE);

        // Time ruler (y = b + 48 .. b + 64).
        if usable {
            let secs = (view.length / SECOND).max(1);
            let step = [1, 2, 5, 10, 15, 30, 60].into_iter().find(|&s| secs / s <= 6).unwrap_or(120);
            let mut s = 0;
            while s <= secs {
                let x = self.at.cut_at((s * SECOND) as f32 / view.length as f32);
                self.fill([x, b + 60, x + 1, b + 65], TRACK);
                if x + 28 <= tr {
                    self.text(&format!("{}:{:02}", s / 60, s % 60), [x + 2, b + 47, x + 36, b + 61], SMALL, DIM, line);
                }
                s += step;
            }
        }

        // Video trim track (y = b + 66 .. b + 98).
        self.text("Clip", [l + 10, b + 66, tl - 8, b + 98], SMALL, DIM, line);
        self.round([tl, b + 68, tr, b + 96], 5, SIDE, true);
        if usable {
            self.round([from, b + 68, to, b + 96], 5, SELECTED, true);
            self.soft([from, b + 68, to, b + 71], 1, SOFT);
            self.soft([from, b + 93, to, b + 96], 1, SOFT);
            for (item, x) in [(TrimStart, from - 9), (TrimStop, to)] {
                let held = self.hover(item) || self.form.dragging.get() == Some(item);
                self.round([x, b + 67, x + 9, b + 97], 3, if held { BRIGHT.0 } else { WHITE }, true);
                self.fill([x + 4, b + 76, x + 5, b + 88], SIDE);
            }
        }

        // Audio tracks + waveforms (y = b + 104 .. b + 158).
        let two = view.tracks >= 2;
        let game_row = if two { [tl, b + 104, tr, b + 128] } else { [tl, b + 104, tr, b + 156] };
        self.draw_audio_track(
            if two { "Game" } else { "Audio" },
            TrimGameMute,
            TrimGameVol,
            trimmer.game_muted,
            trimmer.game_volume,
            game_row,
            &view.game_wave,
            0x26A69A,
        );
        if two {
            self.draw_audio_track(
                "Mic",
                TrimMicMute,
                TrimMicVol,
                trimmer.mic_muted,
                trimmer.mic_volume,
                [tl, b + 132, tr, b + 156],
                &view.mic_wave,
                0xE88B2C,
            );
        }

        // White playhead line spanning ruler + video + audio tracks.
        if usable && let Some(at) = view.at {
            let x = self.at.cut_at(at as f32 / view.length as f32);
            self.fill([x - 1, b + 48, x + 1, b + 160], WHITE);
            self.round([x - 4, b + 47, x + 4, b + 54], 2, WHITE, true);
        }

        // Bottom action row (y = b + 172 .. b + 204): [Rename] [Replace] ... [Back] [Discord] [Save clip].
        let rename = self.at.area(TrimRename);
        self.round(rename, 6, if self.hover(TrimRename) { TRACK } else { GROUP }, true);
        self.round(rename, 6, LINE, false);
        self.text("Rename", rename, SMALL, if self.hover(TrimRename) { WHITE } else { TEXT }, CENTER);

        let repl = self.at.area(TrimReplace);
        let repl_bg = if trimmer.replace { 0x4A2224 } else if self.hover(TrimReplace) { TRACK } else { GROUP };
        self.round(repl, 6, repl_bg, true);
        self.round(repl, 6, if trimmer.replace { ERROR } else { LINE }, false);
        self.text("Replace", repl, SMALL, if trimmer.replace { ERROR } else if self.hover(TrimReplace) { WHITE } else { DIM }, CENTER);

        self.text("Back", self.at.area(TrimBack), PLAIN, if self.hover(TrimBack) { DIM } else { WHITE }, CENTER);
        let disc = self.at.area(TrimDiscord);
        self.round(disc, 7, if self.hover(TrimDiscord) { TRACK } else { SELECTED }, true);
        self.text("Discord", disc, PLAIN, if self.hover(TrimDiscord) { WHITE } else { TEXT }, CENTER);

        let save = self.at.area(TrimSave);
        let save_label = if trimmer.replace { "Replace" } else { "Save clip" };
        let can_save = usable
            && (view.start > 0
                || view.stop < view.length
                || trimmer.effective_game_volume() != 100
                || (view.tracks >= 2 && trimmer.effective_mic_volume() != 100));
        if can_save {
            self.soft(save, 7, if self.hover(TrimSave) { BRIGHT } else { SOFT });
            self.text(save_label, save, PLAIN, WHITE, CENTER);
        } else {
            self.round(save, 7, SELECTED, true);
            self.text(save_label, save, PLAIN, DIM, CENTER);
        }
    }

    /// Draws one audio track row: label, mute toggle, compact volume bar on the left, and waveform bars on the right.
    #[allow(clippy::too_many_arguments)]
    fn draw_audio_track(&self, label: &str, mute_item: Item, vol_item: Item, muted: bool, volume: u32, row: [i32; 4], wave: &[u8], accent: u32) {
        let [tl, top, tr, bot] = row;
        let mute_a = self.at.area(mute_item);
        let vol_a = self.at.area(vol_item);
        let mid_y = (vol_a[1] + vol_a[3]) / 2;
        // Single-line track controls: [mute] Label [---o---] (no vertical overlap between Game and Mic rows).
        let m_bg = if muted { 0x4A2224 } else if self.hover(mute_item) { TRACK } else { SIDE };
        self.round([mute_a[0], mute_a[1] + 1, mute_a[2], mute_a[3] - 1], 4, m_bg, true);
        self.text(if muted { "x" } else { "\u{266A}" }, mute_a, SMALL, if muted { ERROR } else { accent }, CENTER);
        self.text(label, [mute_a[2] + 4, mute_a[1], vol_a[0] - 2, mute_a[3]], SMALL, if muted { DIM } else { TEXT }, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        // Mini volume slider (0..200%)
        let (vl, vr) = (vol_a[0] + 4, vol_a[2] - 4);
        let frac = if muted { 0.0 } else { (volume.min(200) as f32) / 200.0 };
        let knob = vl + (frac * (vr - vl) as f32) as i32;
        self.fill([vl, mid_y - 1, vr, mid_y + 2], TRACK);
        if !muted && knob > vl {
            self.fill([vl, mid_y - 1, knob, mid_y + 2], accent);
        }
        self.circle(knob, mid_y, 5, if muted { DIM } else { WHITE });

        // Waveform lane
        let lane_bg = if muted { SIDE } else { 0x131618 };
        self.round(row, 5, lane_bg, true);
        let bar_rgb = if muted { TRACK } else { accent };
        let inner_h = (bot - top - 6).max(4);
        let center_y = (top + bot) / 2;
        if wave.is_empty() {
            self.fill([tl + 4, center_y, tr - 4, center_y + 1], TRACK);
        } else {
            let count = wave.len();
            let span = (tr - tl - 4).max(1);
            let step = (span as f32 / count as f32).max(1.0);
            let bar_w = (step as i32 - 1).max(1);
            for (i, &amp) in wave.iter().enumerate() {
                let x = tl + 2 + (i as f32 * step) as i32;
                if x + bar_w > tr - 2 {
                    break;
                }
                let half = ((amp as i32 * inner_h / 255) / 2).max(1);
                self.fill([x, center_y - half, x + bar_w, center_y + half], bar_rgb);
            }
        }
    }

    /// A triangle on a dark disc, over the picture.
    fn play_sign(&self, x: i32, y: i32, hover: bool) {
        let scale = self.form.dpi.get() as f32 / 96.0;
        let (x, y) = (self.px(x) as f32, self.px(y) as f32);
        unsafe {
            let (mut disc, mut white) = (std::ptr::null_mut(), std::ptr::null_mut());
            GdipCreateSolidFill(if hover { 0xC0000000 } else { 0x90000000 }, &mut disc);
            GdipCreateSolidFill(0xFF000000 | WHITE, &mut white);
            GdipFillEllipse(self.graphics, disc as _, x - 22.0 * scale, y - 22.0 * scale, 44.0 * scale, 44.0 * scale);
            // A bit to the right, or it looks off.
            let points = [(-6.0, -9.0), (10.0, 0.0), (-6.0, 9.0)].map(|(h, v)| PointF { X: x + h * scale, Y: y + v * scale });
            GdipFillPolygon(self.graphics, white as _, points.as_ptr(), 3, FillModeAlternate);
            GdipDeleteBrush(disc as _);
            GdipDeleteBrush(white as _);
        }
    }

    /// The clips or the screenshots.
    fn clips(&self, draft: &Draft) {
        let shots = self.at.shots;
        let clips = self.form.clips.borrow();
        let chosen = self.form.chosen.borrow();
        let today = unsafe { GetLocalTime() };
        let today = (today.wYear as i32, today.wMonth as i32, today.wDay as i32);
        for (n, path) in clips.iter().enumerate() {
            let [l, t, r, b] = self.at.card(n);
            if b < 0 || t > self.at.bottom() {
                continue;
            }
            let below = b - CAPTION;
            self.picture(path, [l, t, r, below]);
            if let Some(bytes) = self.form.clip_sizes.borrow().get(n) {
                let text = file_size(*bytes);
                let area = [r - 14 - 7 * text.len() as i32, below - 24, r - 6, below - 6];
                self.round(area, 5, SIDE, true);
                self.text(&text, area, SMALL, TEXT, CENTER);
            }
            if let Some(chosen) = &*chosen {
                let (x, y, on) = (l + 17, t + 17, chosen.contains(path));
                self.circle(x, y, 10, if on || self.hover(Play(n)) { WHITE } else { DIM });
                self.circle(x, y, 9, if on { ACCENT } else { SIDE });
                if on {
                    self.round([l, t, r, below], 7, ACCENT, false);
                    self.lines(&[(x - 4, y), (x - 1, y + 3), (x + 4, y - 3)], WHITE);
                }
            } else if !shots && self.hover(Play(n)) {
                let (x, y) = ((l + r) / 2, (t + below) / 2);
                self.circle(x, y, 17, SIDE);
                self.text("\u{E768}", [x - 16, y - 17, x + 18, y + 17], ICON, WHITE, CENTER);
            }
            let file = path.file_stem().unwrap_or_default().to_string_lossy();
            let (name, time) = name_and_time(&file, today).unwrap_or((&file, String::new()));
            // The small line also tells what the icon under the mouse does.
            let asking = self.form.deleting.get() == Some(n);
            let (copy, delete) = (self.hover(ForDiscord(n)), self.hover(Delete(n)));
            let cut = self.hover(Trim(n));
            let (has_copy, delete_copy) = (self.form.copies.borrow().get(n) == Some(&true), self.hover(DeleteCopy(n)));
            let (small, rgb) = match () {
                _ if asking => ("Delete forever?", ERROR),
                _ if cut => ("Trim", ACCENT),
                _ if delete => ("Delete", ERROR),
                _ if delete_copy => ("Delete copy", ERROR),
                _ if copy && has_copy => ("For Discord", ACCENT),
                _ if copy && shots => ("Copy", ACCENT),
                _ if copy => ("Copy for Discord", ACCENT),
                _ => (time.as_str(), DIM),
            };
            let line = DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS;
            let end = if chosen.is_some() { r } else if shots { r - 58 } else if has_copy { r - 114 } else { r - 86 };
            self.text(name, [l, below + 5, end, below + 25], PLAIN, TEXT, line);
            self.text(small, [l, below + 25, end, below + 42], SMALL, rgb, line);
            if chosen.is_some() {
                continue;
            }
            if has_copy {
                // The copy icon with a small cross on its corner.
                let area = self.at.area(DeleteCopy(n));
                let rgb = if delete_copy { ERROR } else { DIM };
                self.clip_icon(DeleteCopy(n), rgb);
                let (x, y) = (area[2] - 7, area[3] - 8);
                self.circle(x, y, 6, BACK);
                self.lines(&[(x - 3, y - 3), (x + 3, y + 3)], rgb);
                self.lines(&[(x + 3, y - 3), (x - 3, y + 3)], rgb);
            }
            if !shots {
                self.clip_icon(Trim(n), if cut { ACCENT } else { DIM });
            }
            self.clip_icon(ForDiscord(n), if copy { ACCENT } else { DIM });
            self.clip_icon(Delete(n), if asking || delete { ERROR } else { DIM });
        }
        match clips.len() {
            0 => {}
            1 => self.group_title(if shots { "1 screenshot" } else { "1 clip" }, CLIPS_TOP - self.at.scroll),
            n => self.group_title(&format!("{n} {}", if shots { "screenshots" } else { "clips" }), CLIPS_TOP - self.at.scroll),
        }
        if chosen.is_none() && !clips.is_empty() {
            self.text("Select", self.at.area(Select), SMALL, if self.hover(Select) { WHITE } else { DIM }, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
        }
        // Clips scroll under the header, search/sort bar, and the buttons.
        self.fill([SIDE_WIDTH, 0, self.at.width + 1, CLIPS_BAR_BOTTOM], BACK);
        self.fill([SIDE_WIDTH, self.at.bottom(), self.at.width + 1, self.at.height + 1], BACK);
        let max = self.at.max_scroll(clips.len());
        if max > 0 {
            let (top, space) = (CLIPS_BAR_BOTTOM, self.at.bottom() - CLIPS_BAR_BOTTOM - 6);
            let length = (space * space / (space + max)).max(24);
            let y = top + (space - length) * self.at.scroll / max;
            self.round([self.at.width - 9, y, self.at.width - 5, y + length], 2, TRACK, true);
        }
        if clips.is_empty() {
            let searching = !self.form.clip_search.borrow().is_empty();
            let text = if searching {
                if shots { "No screenshots match your search.".into() } else { "No clips match your search.".into() }
            } else if shots {
                format!("No screenshots yet. {} takes one.", draft.label(ShotKey))
            } else {
                format!("No clips yet. {} saves one.", draft.label(SaveKey))
            };
            self.text(&text, [LEFT, CLIPS_BAR_BOTTOM, self.at.right(), self.at.bottom()], PLAIN, DIM, CENTER);
        }
        let rgb = if self.hover(Folder) { WHITE } else { ACCENT };
        self.text("Open folder", self.at.area(Folder), PLAIN, rgb, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
        if self.form.can_filter() && chosen.is_none() {
            let game = self.form.game.borrow();
            self.dropdown_value(Games, if game.is_empty() { "All games" } else { &game }, true);
        }
        if chosen.is_none() {
            let search_area @ [sl, st, sr, sb] = self.at.area(ClipSearch);
            let active = self.form.searching.get();
            let query = self.form.clip_search.borrow();
            self.round(search_area, 6, GROUP, true);
            self.round(search_area, 6, if active { ACCENT } else if self.hover(ClipSearch) { TRACK } else { LINE }, false);
            let placeholder = if shots { "Search screenshots..." } else { "Search clips..." };
            let shown = if active { format!("{query}|") } else if query.is_empty() { placeholder.into() } else { query.clone() };
            let text_rgb = if !active && query.is_empty() { DIM } else { TEXT };
            self.text(&shown, [sl + 10, st, sr - 10, sb], SMALL, text_rgb, DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
            self.dropdown_value(ClipSort, CLIP_SORTS[self.form.clip_sort.get()], true);
        }
    }

    /// The curve of the logo, next to the page that is open.
    fn crust(&self, left: i32, top: i32) {
        let at = |x: f32, y: f32| (self.px(left) as f32 + x * self.form.dpi.get() as f32 / 96.0, self.px(top) as f32 + y * self.form.dpi.get() as f32 / 96.0);
        let [a, b, c, d] = [(3.6, 1.6), (1.4, 7.0), (1.4, 15.0), (3.6, 20.4)].map(|(x, y)| at(x, y));
        unsafe {
            let mut pen = std::ptr::null_mut();
            GdipCreatePen1(0xFF000000 | ACCENT, 2.6 * self.form.dpi.get() as f32 / 96.0, UnitPixel, &mut pen);
            GdipSetPenLineCap197819(pen, LineCapRound, LineCapRound, DashCapFlat);
            GdipDrawBezier(self.graphics, pen, a.0, a.1, b.0, b.1, c.0, c.1, d.0, d.1);
            GdipDeletePen(pen);
        }
    }

    /// The icon of a button under a clip, 18 wide and high. It is drawn on a grid of 24, like the icons of the pages.
    fn clip_icon(&self, item: Item, rgb: u32) {
        let [l, t, r, b] = self.at.area(item);
        let scale = 18.0 / 24.0 * self.form.dpi.get() as f32 / 96.0;
        let (left, top) = (self.px((l + r) / 2 - 9) as f32, self.px((t + b) / 2 - 9) as f32);
        unsafe {
            let mut pen = std::ptr::null_mut();
            GdipCreatePen1(0xFF000000 | rgb, 1.7 * scale, UnitPixel, &mut pen);
            GdipSetPenLineCap197819(pen, LineCapRound, LineCapRound, DashCapFlat);
            GdipSetPenLineJoin(pen, LineJoinRound);
            let lines = |points: &[(f32, f32)]| {
                let points: Vec<_> = points.iter().map(|(x, y)| PointF { X: left + x * scale, Y: top + y * scale }).collect();
                GdipDrawLines(self.graphics, pen, points.as_ptr(), points.len() as i32);
            };
            match item {
                // Scissors.
                Trim(_) => {
                    for y in [6.8, 17.2] {
                        GdipDrawEllipse(self.graphics, pen, left + 3.6 * scale, top + (y - 2.8) * scale, 5.6 * scale, 5.6 * scale);
                    }
                    lines(&[(8.7, 8.6), (20.0, 17.6)]);
                    lines(&[(8.7, 15.4), (20.0, 6.4)]);
                }
                Delete(_) => {
                    lines(&[(4.5, 7.0), (19.5, 7.0)]);
                    lines(&[(9.5, 7.0), (9.5, 4.0), (14.5, 4.0), (14.5, 7.0)]);
                    lines(&[(6.5, 7.0), (7.3, 20.0), (16.7, 20.0), (17.5, 7.0)]);
                }
                _ => {
                    let path = crate::popup::rounded(left + 9.0 * scale, top + 9.0 * scale, 11.0 * scale, 11.0 * scale, 2.8 * scale);
                    GdipDrawPath(self.graphics, pen, path);
                    GdipDeletePath(path);
                    lines(&[(5.6, 15.0), (4.6, 14.4), (4.0, 13.2), (4.0, 6.8), (4.8, 4.8), (6.8, 4.0), (13.2, 4.0), (14.4, 4.6), (15.0, 5.6)]);
                }
            }
            GdipDeletePen(pen);
        }
    }

    /// The icon of a page, 20 wide and high. It is drawn on a grid of 24.
    fn icon(&self, page: usize, left: i32, top: i32, rgb: u32) {
        let scale = 20.0 / 24.0 * self.form.dpi.get() as f32 / 96.0;
        let (left, top) = (self.px(left) as f32, self.px(top) as f32);
        unsafe {
            let (mut pen, mut brush) = (std::ptr::null_mut(), std::ptr::null_mut());
            GdipCreatePen1(0xFF000000 | rgb, 1.7 * scale, UnitPixel, &mut pen);
            GdipSetPenLineCap197819(pen, LineCapRound, LineCapRound, DashCapFlat);
            GdipSetPenLineJoin(pen, LineJoinRound);
            GdipCreateSolidFill(0xFF000000 | rgb, &mut brush);
            let line = |x1: f32, y1: f32, x2: f32, y2: f32| {
                GdipDrawLine(self.graphics, pen, left + x1 * scale, top + y1 * scale, left + x2 * scale, top + y2 * scale);
            };
            let circle = |x: f32, y: f32, radius: f32| {
                GdipDrawEllipse(self.graphics, pen, left + (x - radius) * scale, top + (y - radius) * scale, 2.0 * radius * scale, 2.0 * radius * scale);
            };
            let square = |x: f32, y: f32, width: f32, height: f32, radius: f32| {
                let path = crate::popup::rounded(left + x * scale, top + y * scale, width * scale, height * scale, radius * scale);
                GdipDrawPath(self.graphics, pen, path);
                GdipDeletePath(path);
            };
            match page {
                RECORDING => {
                    circle(12.0, 12.0, 8.0);
                    GdipFillEllipse(self.graphics, brush as _, left + 9.0 * scale, top + 9.0 * scale, 6.0 * scale, 6.0 * scale);
                }
                CLIPS => {
                    square(3.5, 5.5, 17.0, 13.0, 3.2);
                    let points = [(10.5, 9.7), (14.2, 12.0), (10.5, 14.3)].map(|(x, y)| PointF { X: left + x * scale, Y: top + y * scale });
                    GdipFillPolygon(self.graphics, brush as _, points.as_ptr(), 3, FillModeAlternate);
                    GdipDrawPolygon(self.graphics, pen, points.as_ptr(), 3);
                }
                SCREENSHOTS => {
                    square(3.5, 5.5, 17.0, 13.0, 3.2);
                    circle(8.6, 9.9, 1.3);
                    // A mountain.
                    line(6.2, 18.3, 13.8, 10.9);
                    line(13.8, 10.9, 20.3, 16.4);
                }
                SOUND => {
                    for (x, half) in [(4.5, 1.7), (8.25, 4.5), (12.0, 7.2), (15.75, 3.7), (19.5, 1.7)] {
                        line(x, 12.0 - half, x, 12.0 + half);
                    }
                }
                HOTKEYS => {
                    square(4.2, 4.2, 15.6, 15.6, 4.0);
                    line(9.0, 15.3, 15.0, 15.3);
                }
                HELP => {
                    circle(12.0, 12.0, 8.0);
                    // A question mark.
                    for [x1, y1, x2, y2, x3, y3, x4, y4] in [[9.7, 10.0, 9.7, 7.0, 14.3, 7.0, 14.3, 10.0], [14.3, 10.0, 14.3, 11.7, 12.0, 11.6, 12.0, 13.4]] {
                        let (x, y) = (|n: f32| left + n * scale, |n: f32| top + n * scale);
                        GdipDrawBezier(self.graphics, pen, x(x1), y(y1), x(x2), y(y2), x(x3), y(y3), x(x4), y(y4));
                    }
                    GdipFillEllipse(self.graphics, brush as _, left + 11.0 * scale, top + 15.2 * scale, 2.0 * scale, 2.0 * scale);
                }
                _ => {
                    for (x, y) in [(14.5, 8.0), (9.5, 16.0)] {
                        line(4.0, y, x - 2.5, y);
                        circle(x, y, 2.5);
                        line(x + 2.5, y, 20.0, y);
                    }
                }
            }
            GdipDeleteBrush(brush as _);
            GdipDeletePen(pen);
        }
    }

    fn sidebar(&self) {
        self.fill([0, 0, SIDE_WIDTH, self.at.height + 1], SIDE);
        if self.at.banner {
            self.sidebar_banner();
        }
        self.fill([SIDE_WIDTH - 1, 0, SIDE_WIDTH, self.at.height + 1], LINE);
        self.title();
        if self.at.banner {
            let (_, recording) = self.form.live_state.get();
            let active = self.form.active_game.borrow();
            let (label, label_rgb, game) = match (recording, active.as_ref()) {
                (true, Some(g)) => ("Recording", ERROR, banner_display_name(&g.name)),
                (true, None) => ("Recording", ERROR, "Desktop".into()),
                (false, Some(g)) => ("Clipping", ACCENT, banner_display_name(&g.name)),
                (false, None) => ("", DIM, String::new()),
            };
            let line = DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS;
            self.text(label, [20, 52, SIDE_WIDTH - 12, 69], SMALL, label_rgb, line);
            self.text(&game, [20, 68, SIDE_WIDTH - 12, 90], PLAIN, WHITE, line);
        }
        for (n, (name, _)) in PAGES.iter().enumerate() {
            let a @ [l, t, r, b] = self.at.area(Page(n));
            let open = self.form.page.get() == n;
            if open {
                self.round(a, 7, SELECTED, true);
                self.crust(l + 3, t + 7);
            }
            let rgb = if open || self.hover(Page(n)) { WHITE } else { DIM };
            self.icon(n, l + 14, t + 8, rgb);
            self.text(name, [l + 45, t, r, b], PLAIN, rgb, DT_VCENTER | DT_SINGLELINE);
        }
    }

    /// Faded official game banner backdrop drawn behind the Crust logo in the top of the sidebar.
    fn sidebar_banner(&self) {
        let dpi = self.form.dpi.get();
        let (_, recording) = self.form.live_state.get();
        if let Some(g) = self.form.active_game.borrow_mut().as_mut() {
            g.ensure_dpi(dpi);
            if let Some((_, pic)) = &g.bitmap {
                let (w, h) = (self.px(SIDE_WIDTH - 1), self.px(BANNER_H));
                unsafe {
                    let from = CreateCompatibleDC(Some(self.dc));
                    let old = SelectObject(from, pic.0.into());
                    let _ = BitBlt(self.dc, 0, 0, w, h, Some(from), 0, 0, SRCCOPY);
                    SelectObject(from, old);
                    let _ = DeleteDC(from);
                }
                return;
            }
        }
        let accent = if recording {
            0xE53935
        } else {
            self.form.active_game.borrow().as_ref().map_or(ACCENT, |g| g.accent)
        };
        let top_color = blend_rgb(SIDE, accent, 38);
        let [from, to] = [PointF { X: 0.0, Y: -1.0 }, PointF { X: 0.0, Y: self.px(BANNER_H) as f32 + 1.0 }];
        unsafe {
            let mut brush = std::ptr::null_mut();
            GdipCreateLineBrush(&from, &to, 0xFF000000 | top_color, 0xFF000000 | SIDE, WrapModeTileFlipXY, &mut brush);
            GdipFillRectangle(self.graphics, brush as _, 0.0, 0.0, self.px(SIDE_WIDTH - 1) as f32, self.px(BANNER_H) as f32);
            GdipDeleteBrush(brush as _);
        }
    }

    fn paint(&self) {
        let draft = self.form.draft.borrow();
        let page = self.form.page.get();
        self.fill([0, 0, self.at.width + 1, self.at.height + 1], BACK);
        let trimmer = self.form.trim.borrow();
        match &*trimmer {
            Some(t) => self.trimming(t),
            None if self.form.gallery() => self.clips(&draft),
            None => {}
        }
        self.sidebar();
        let title_x = if trimmer.is_some() { LEFT + 68 } else { LEFT };
        self.text(if trimmer.is_some() { "Clip editor" } else { PAGES[page].0 }, [title_x, 0, title_x + 200, HEADER_HEIGHT], HEADING, TEXT, DT_VCENTER | DT_SINGLELINE);
        for item in [Minimize, Maximize, Close] {
            let [l, t, r, b] = self.at.area(item);
            if self.hover(item) {
                self.round([l + 2, t + 2, r - 2, b - 2], 6, SELECTED, true);
            }
            let (x, rgb) = (l + 13, if self.hover(item) { WHITE } else { DIM });
            match item {
                Minimize => self.lines(&[(x, 28), (x + 10, 28)], rgb),
                Maximize if unsafe { IsZoomed(self.form.window) }.as_bool() => {
                    self.round([x, 26, x + 7, 33], 2, rgb, false);
                    self.lines(&[(x + 3, 23), (x + 10, 23), (x + 10, 30)], rgb);
                }
                Maximize => self.round([x, 23, x + 10, 33], 2, rgb, false),
                _ => {
                    self.lines(&[(x, 23), (x + 10, 33)], rgb);
                    self.lines(&[(x + 10, 23), (x, 33)], rgb);
                }
            }
        }
        let right = self.at.right();
        for (name, rows) in PAGES[page].1 {
            let (top, bottom) = (rows[0], rows[rows.len() - 1]);
            self.group_title(name, top);
            self.round([LEFT, top, right, bottom], 8, GROUP, true);
            if self.form.glass {
                self.round([LEFT, top, right, bottom], 8, LINE, false);
            }
            for y in &rows[1..rows.len() - 1] {
                self.fill([LEFT + INSET, *y, right - INSET, y + 1], LINE);
            }
        }

        let ram = draft.config.replay_seconds as u64 * draft.config.bitrate_mbps as u64 / 8;
        let ram = if draft.config.hevc { ram * 2 / 3 } else { ram };
        let (note, rgb) = if draft.config.drive {
            (" on the drive", DIM)
        } else if ram > crate::total_memory() / 8 {
            (", a lot for this PC. Lower the length or bit rate.", ERROR)
        } else {
            (" of RAM", DIM)
        };
        let ram = format!("Up to {ram} MB{note}");
        match page {
            RECORDING => {
                self.slider(Length, "Replay length", &draft, Some((&ram, rgb)));
                self.dropdown(Storage, "Keep replay in", true, &draft);
                self.text("For replays and recordings", [LEFT + 100, 366, right - 2, 386], SMALL, TEXT, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
                if self.form.hdr.get() {
                    self.text("HDR is on, so colors may look wrong", [LEFT + 100, 212, right - 2, 232], SMALL, ERROR, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
                }
                self.slider(Bitrate, if draft.config.quality > 0 { "Highest bit rate" } else { "Bit rate" }, &draft, None);
                self.dropdown(Quality, "Quality", true, &draft);
                self.dropdown(Source, "Capture", true, &draft);
                self.dropdown_value(Monitor, &draft.label(Monitor), draft.choices(Monitor).0.len() > 1 || config::only_window(&draft.config.monitor));
                self.dropdown(Resolution, "Resolution", true, &draft);
                self.dropdown(Rate, "Frame rate", true, &draft);
                // The game's own size has nothing to stretch.
                let usable = draft.config.video_size.is_some();
                self.switch(Stretch, "Stretch to fill", usable, usable && draft.config.stretch);
                self.switch(Hevc, "Smaller video (HEVC)", true, draft.config.hevc);
                self.switch(Mouse, "Show the mouse", true, draft.config.mouse);
            }
            SOUND => {
                self.dropdown(PcSound, "Sound to record", true, &draft);
                self.dropdown(PcDevice, "Output", draft.config.pc_sound, &draft);
                self.slider(PcVolume, "Game volume", &draft, None);
                self.slider(DiscordVolume, "Discord volume", &draft, None);
                let muted = draft.config.mic && self.form.original.borrow().mic && MUTED.load(Ordering::Relaxed);
                self.dropdown(MicDevice, "Input", draft.config.mic, &draft);
                self.slider(MicVolume, "Microphone volume", &draft, None);
                self.switch(Mic, if muted { "Record microphone (off by hotkey)" } else { "Record microphone" }, true, draft.config.mic);
                self.dropdown(MicFile, "Separate audio", draft.config.mic, &draft);
                self.dropdown(MicNoise, "Noise suppression", draft.config.mic, &draft);
                if draft.config.mic {
                    let level = self.form.mic_meter.borrow().as_ref().map_or(0, |m| m.level());
                    self.text("Test", [right - 208, 276, right - 166, 296], SMALL, DIM, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
                    let bar = [right - 160, 283, right - 2, 291];
                    self.round(bar, 4, TRACK, true);
                    let fill_w = ((bar[2] - bar[0]) as u32 * level.min(1000) / 1000) as i32;
                    if fill_w >= 4 {
                        let rgb = if level > 920 { ERROR } else if level > 700 { 0xF5A623 } else { 0x26A69A };
                        self.round([bar[0], bar[1], bar[0] + fill_w, bar[3]], 4, rgb, true);
                    }
                }
                self.slider(OwnVolume, "Notification sounds", &draft, None);
            }
            HOTKEYS => {
                self.text("Click a key to change it", [LEFT + 100, 60, right - 2, 80], SMALL, TEXT, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
                self.link(RecordKey, "Start or stop recording", &draft.label(RecordKey));
                self.link(SaveKey, "Save replay", &draft.label(SaveKey));
                self.link(ShotKey, "Take a screenshot", &draft.label(ShotKey));
                self.link(MicKey, "Turn microphone on or off", &draft.label(MicKey));
                self.link(DiscordKey, "Copy last clip for Discord", &draft.label(DiscordKey));
                self.link(OnOffKey, "Turn Crust on or off", &draft.label(OnOffKey));
            }
            APP => {
                self.recorders();
                self.link(Browse, "Save to", &draft.config.output.display().to_string());
                self.switch(DesktopFolder, "Own folder for desktop clips", true, draft.config.desktop_folder);
                self.switch(TrimmedFolder, "Own folder for trimmed clips", true, draft.config.trimmed_folder);
                self.dropdown(StorageLimit, "Auto-delete oldest", true, &draft);
                self.dropdown(DiscordFormat, "Discord copies", true, &draft);
                let usable = !status::APP.is_empty();
                self.switch(Status, "Discord status", usable, usable && draft.config.discord_status);
                self.switch(Boost, "High priority when busy", true, draft.config.boost);
                self.dropdown(Gpu, "Encoder GPU", true, &draft);
                self.switch(Startup, "Start with Windows", true, draft.config.autostart);
                self.switch(Auto, "Turn on and off with games", true, draft.config.auto_on_off);
                self.update();
            }
            HELP => {
                self.link(Report, "Report a bug", "Open GitHub");
                self.link(Log, "Log file", "Show in folder");
                self.link(Discord, "Questions or ideas?", "Join Discord");
                self.link(Donate, "Like Crust?", "Donate");
                let thanks = "Thank you for helping us make Crust better. We appreciate every report, even a small one.";
                self.text(thanks, [LEFT + 2, 288, right, 324], SMALL, DIM, DT_WORDBREAK);
            }
            _ => {}
        }
        if self.at.footer {
            self.footer();
        }
        if let (true, Some(item)) = (self.form.keyboard.get(), self.form.focus.get()) {
            let [l, t, r, b] = self.at.area(item);
            self.round([l - 3, t - 1, r + 3, b + 1], 6, TEXT, false);
        }
        if let (Some(item), true) = self.form.resting.get() {
            self.explain(item);
        }
    }

    /// A small box with what a setting does, under its name, or above it when there is no room.
    fn explain(&self, item: Item) {
        const PAD: i32 = 10;
        let Some(text) = about(item) else { return };
        let running = match &*self.form.others.borrow() {
            Others::Apps(apps) => apps.join(", "),
            Others::Xbox => "Xbox recording".into(),
            Others::Nvidia => "NVIDIA overlay".into(),
            Others::Nobody => "no other recorder".into(),
        };
        let text = &if item == Recorders { format!("{text} Running now: {running}.") } else { text.into() };
        let [l, t, _, b] = self.at.name_area(item);
        let mut size = RECT { right: self.px(270), ..Default::default() };
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            SelectObject(self.dc, self.form.fonts.get()[SMALL].into());
            DrawTextW(self.dc, &mut wide, &mut size, DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX);
        }
        // Rounded up, or the last word may not fit.
        let [width, height] = [size.right, size.bottom].map(|n| n * 96 / self.form.dpi.get() + 2);
        let box_height = height + 2 * PAD - 4;
        let top = if b + 4 + box_height > self.at.height - 4 { t - 4 - box_height } else { b + 4 };
        let area = [l, top, l + width + 2 * PAD, top + box_height];
        self.round(area, 7, TRACK, true);
        self.round([area[0] + 1, area[1] + 1, area[2] - 1, area[3] - 1], 6, SELECTED, true);
        self.text(text, [l + PAD, top + PAD - 2, l + PAD + width, top + PAD + height], SMALL, TEXT, DT_WORDBREAK);
    }

    /// What can be done with the chosen clips.
    fn choices(&self, chosen: &[PathBuf]) {
        let line = DT_VCENTER | DT_SINGLELINE;
        let [all, stop, delete] = [SelectAll, SelectStop, DeleteSelected].map(|i| self.at.area(i));
        self.text(&format!("{} selected", chosen.len()), [LEFT, all[1], all[0], all[3]], PLAIN, TEXT, line);
        let light = |item| if self.hover(item) { DIM } else { WHITE };
        self.text(if chosen.len() < self.form.clips.borrow().len() { "Select all" } else { "Select none" }, all, PLAIN, light(SelectAll), CENTER);
        self.text("Cancel", stop, PLAIN, light(SelectStop), CENTER);
        let (text, rgb, back) = match () {
            _ if chosen.is_empty() => ("Delete", DIM, SELECTED),
            _ if self.form.sure.get() => ("Delete forever?", WHITE, 0xB8322F),
            _ => ("Delete", ERROR, if self.hover(DeleteSelected) { TRACK } else { SELECTED }),
        };
        self.round(delete, 7, back, true);
        self.text(text, delete, PLAIN, rgb, CENTER);
    }

    fn footer(&self) {
        if let Some(chosen) = &*self.form.chosen.borrow() {
            return self.choices(chosen);
        }
        let error = self.form.error.borrow();
        let saving = format!("Saving {CLEARS}");
        let (note, rgb, top) = if !error.is_empty() {
            (error.as_str(), ERROR, 60)
        } else {
            (saving.as_str(), DIM, 52)
        };
        self.text(note, [LEFT, self.at.height - top, self.at.area(Cancel)[0] - 4, self.at.height - 10], SMALL, rgb, DT_WORDBREAK | DT_END_ELLIPSIS);
        if !self.form.changed() {
            return;
        }
        self.text("Cancel", self.at.area(Cancel), PLAIN, if self.hover(Cancel) { DIM } else { WHITE }, CENTER);
        self.soft(self.at.area(Save), 7, if self.hover(Save) { BRIGHT } else { SOFT });
        self.text("Save", self.at.area(Save), PLAIN, WHITE, CENTER);
    }
}

impl Form {
    fn layout(&self) -> Layout {
        // Rounded up, because sizes in pixels are rounded down.
        let unscaled = |n: i32| (n * 96 + self.dpi.get() - 1) / self.dpi.get();
        let (width, height) = self.size.get();
        let footer = self.changed() || !self.error.borrow().is_empty() || self.chosen.borrow().is_some();
        let (on, recording) = self.live_state.get();
        let banner = on && (recording || self.active_game.borrow().is_some());
        let cut = self.trim.borrow().as_ref().map_or((0.0, 1.0), |t| {
            let v = t.view.lock().unwrap();
            if v.length == 0 { (0.0, 1.0) } else { (v.start as f32 / v.length as f32, v.stop as f32 / v.length as f32) }
        });
        Layout { width: unscaled(width), height: unscaled(height), scroll: self.scroll.get(), footer, shots: self.page.get() == SCREENSHOTS, banner, cut }
    }

    /// Whether there is something to save.
    fn changed(&self) -> bool {
        self.draft.borrow().config != *self.original.borrow()
    }

    /// The controls that can be used now.
    fn items(&self) -> Vec<(Item, [i32; 4])> {
        let (at, page) = (self.layout(), self.page.get());
        // Screenshots have the same controls as clips.
        let page = if self.trim.borrow().is_some() { ALL } else if at.shots { CLIPS } else { page };
        let choosing = self.chosen.borrow().is_some();
        let fixed = ITEMS.iter().filter(|(i, p, _)| {
            (*p == page || *p == ALL)
                && (self.changed() || !matches!(i, Save | Cancel))
                && (*i != Games || self.can_filter() && !choosing)
                && (!matches!(i, ClipSearch | ClipSort) || !choosing)
                && !(choosing && matches!(i, Save | Cancel))
        });
        let mut items: Vec<_> = fixed.map(|(i, ..)| (*i, at.area(*i))).collect();
        if page == ALL {
            let two = self.trim.borrow().as_ref().is_some_and(|t| t.view.lock().unwrap().tracks >= 2);
            // Put TrimSeek before TrimStart/TrimStop so dragging the handles always takes priority.
            let mut trim_items = vec![
                TrimPrev, TrimNext, TrimReveal, TrimPlay, TrimBack5, TrimToggle, TrimFwd5,
                TrimSeek, TrimStart, TrimStop, TrimGameMute, TrimGameVol, TrimRename, TrimReplace, TrimBack, TrimDiscord, TrimSave,
            ];
            if two {
                trim_items.extend([TrimMicMute, TrimMicVol]);
            }
            items.extend(trim_items.into_iter().map(|i| (i, at.area(i))));
        }
        if page == CLIPS && choosing {
            items.extend((0..self.clips.borrow().len()).map(Play).chain([SelectAll, SelectStop, DeleteSelected]).map(|i| (i, at.area(i))));
        } else if page == CLIPS {
            if !self.clips.borrow().is_empty() {
                items.push((Select, at.area(Select)));
            }
            for n in 0..self.clips.borrow().len() {
                items.extend([Play(n), Trim(n), ForDiscord(n), Delete(n)].into_iter().filter(|i| !at.shots || *i != Trim(n)).map(|i| (i, at.area(i))));
                if self.copies.borrow().get(n) == Some(&true) {
                    items.push((DeleteCopy(n), at.area(DeleteCopy(n))));
                }
            }
        }
        items
    }

    /// With one game there is nothing to choose.
    /// Whether the page shows clips or screenshots.
    fn gallery(&self) -> bool {
        matches!(self.page.get(), CLIPS | SCREENSHOTS)
    }

    fn can_filter(&self) -> bool {
        self.games.borrow().len() > 1
    }

    fn hit(&self, (x, y): (i32, i32)) -> Option<(Item, [i32; 4])> {
        let clips = CLIPS_BAR_BOTTOM..self.layout().bottom();
        // The last one, because the icons are on top of their card.
        self.items().into_iter().rfind(|(i, [l, t, r, b])| {
            (*l..*r).contains(&x) && (*t..*b).contains(&y) && (!matches!(i, Select | Play(_) | Trim(_) | ForDiscord(_) | Delete(_) | DeleteCopy(_)) || clips.contains(&y))
        })
    }

    /// The setting whose name is there.
    fn name_at(&self, (x, y): (i32, i32)) -> Option<Item> {
        let (at, page) = (self.layout(), self.page.get());
        ITEMS.iter().filter(|(i, p, _)| *p == page && about(*i).is_some()).map(|i| i.0).find(|i| {
            let [l, t, r, b] = at.name_area(*i);
            (l..r).contains(&x) && (t..b).contains(&y)
        })
    }

    /// Hides the explanation, and shows the one of `item` if the mouse stays there.
    fn rest_on(&self, item: Option<Item>) {
        if self.resting.get().0 == item {
            return;
        }
        if self.resting.replace((item, false)).1 {
            self.redraw();
        }
        unsafe {
            if item.is_some() {
                SetTimer(Some(self.window), 1, 450, None);
            } else {
                let _ = KillTimer(Some(self.window), 1);
            }
        }
    }

    fn look_for_sound_devices(&self) {
        let mut draft = self.draft.borrow_mut();
        (draft.microphones, draft.outputs) = (crate::audio::microphones(), crate::audio::outputs());
        drop(draft);
        self.sync_mic_meter();
    }

    /// Starts, updates, or stops the live microphone test meter so it never runs outside the Audio page.
    fn sync_mic_meter(&self) {
        let (want, device, vol, noise) = {
            let c = &self.draft.borrow().config;
            (self.page.get() == SOUND && c.mic, c.mic_device.clone(), c.mic_volume, c.mic_noise)
        };
        let mut meter = self.mic_meter.borrow_mut();
        if !want {
            if meter.take().is_some() {
                let _ = unsafe { KillTimer(Some(self.window), MIC_METER) };
            }
            return;
        }
        if let Some(m) = meter.as_ref()
            && m.device() == device
        {
            m.update(vol, noise);
            return;
        }
        *meter = Some(crate::audio::MicMeter::start(device, vol, noise));
        unsafe { SetTimer(Some(self.window), MIC_METER, 50, None) };
    }

    fn redraw_mic_meter(&self) {
        if self.page.get() != SOUND || !self.draft.borrow().config.mic {
            return;
        }
        let r = self.layout().right();
        let [left, top, right, bottom] = [r - 164, 278, r, 296].map(|n| n * self.dpi.get() / 96);
        let _ = unsafe { InvalidateRect(Some(self.window), Some(&RECT { left, top, right, bottom }), false) };
    }

    fn look_for_monitors(&self) {
        self.draft.borrow_mut().monitors = crate::screens::all().into_iter().map(|s| (s.id, s.name)).collect();
        self.look_for_hdr();
    }

    fn look_for_hdr(&self) {
        self.hdr.set(screens::is_hdr(&self.draft.borrow().config.monitor));
    }

    /// Lets the user pick from a list under it.
    fn choose(&self, item: Item) {
        match item {
            Monitor => {
                self.look_for_monitors();
                // So the list fits on the screen.
                self.draft.borrow_mut().open = crate::game::open().into_iter().take(18).collect();
            }
            MicDevice | PcDevice => self.look_for_sound_devices(),
            _ => {}
        }
        let (all, current) = self.draft.borrow().choices(item);
        if item == Monitor && all.len() == 1 && all[0].0 != GAME {
            return;
        }
        if let Some(n) = self.pick(item, &all, &current) {
            if item == Resolution && all[n].0 == CUSTOM {
                self.typed.replace(Some(String::new()));
                return self.focus.set(Some(item));
            }
            self.draft.borrow_mut().choose(item, &all[n].0);
            if matches!(item, Source | Monitor) {
                self.look_for_hdr();
            }
        }
    }

    /// Shows a list of ids and names under an item. Returns which one was clicked.
    fn pick(&self, item: Item, all: &[(String, String)], current: &str) -> Option<usize> {
        let [l, t, r, b] = self.layout().area(item).map(|n| n * self.dpi.get() / 96);
        let mut corner = POINT { x: l, y: t };
        let _ = unsafe { ClientToScreen(self.window, &mut corner) };
        let under = RECT { left: corner.x, top: corner.y, right: corner.x + r - l, bottom: corner.y + b - t };
        let mark = |id: &str| if id == current { "\u{2713}" } else { "" }.to_string();
        let entries: Vec<_> = all.iter().enumerate().map(|(n, (id, name))| (n + 1, name.clone(), mark(id))).collect();
        // Messages of this window go on meanwhile, so nothing may be borrowed here.
        let picked = crate::menu::show(&entries, Some(under)).unwrap_or_else(|| crate::windows_menu(self.window, &entries));
        picked.checked_sub(1)
    }

    fn choose_game(&self) {
        // The newest ones, so the list fits on the screen.
        let games: Vec<_> = self.games.borrow().iter().take(18).cloned().collect();
        let all: Vec<_> = std::iter::once((String::new(), "All games".to_string())).chain(games.into_iter().map(|g| (g.clone(), g))).collect();
        let current = self.game.borrow().clone();
        if let Some(n) = self.pick(Games, &all, &current) {
            self.game.replace(all[n].0.clone());
            self.scroll.set(0);
            self.look_for_clips();
        }
    }

    fn choose_sort(&self) {
        let all: Vec<_> = CLIP_SORTS.iter().map(|s| ((*s).to_string(), (*s).to_string())).collect();
        let current = CLIP_SORTS[self.clip_sort.get()];
        if let Some(n) = self.pick(ClipSort, &all, current) {
            self.clip_sort.set(n);
            self.scroll.set(0);
            self.look_for_clips();
        }
    }

    fn look_for_others(&self) {
        let found = others::look();
        // An app that was just opened is asked to close first, too.
        let before = self.others.replace(found.clone());
        let nothing_new = matches!((&before, &found), (Others::Apps(old), Others::Apps(now)) if now.iter().all(|a| old.contains(a)));
        if !nothing_new && self.closing.replace(Closing::No) != Closing::No {
            self.error.borrow_mut().clear();
        }
    }

    /// Asks other recorders to close.
    fn close_others(&self) {
        match (&*self.others.borrow(), self.closing.get()) {
            (Others::Apps(apps), Closing::No) => {
                others::close(apps);
                self.closing.set(Closing::Asked);
            }
            (Others::Apps(apps), Closing::ObsStays) => {
                others::end(apps);
                self.closing.set(Closing::ObsEnded);
            }
            (Others::Xbox, _) => {
                crate::open("ms-settings:gaming-gamedvr".as_ref());
                return;
            }
            (Others::Nvidia, _) => {
                *self.error.borrow_mut() = "Only NVIDIA's own menu can turn off Instant Replay. Press Alt+Z.".into();
                return;
            }
            _ => return,
        }
        self.error.borrow_mut().clear();
        unsafe { SetTimer(Some(self.window), CLOSED, 2500, None) };
    }

    /// Looks whether they closed, and ends those that only hid.
    fn others_closed(&self) {
        self.look_for_others();
        let Others::Apps(apps) = self.others.borrow().clone() else { return };
        let hidden: Vec<_> = apps.iter().copied().filter(|a| *a != "OBS").collect();
        let (next, error) = match self.closing.get() {
            Closing::Asked if !hidden.is_empty() => {
                others::end(&hidden);
                self.closing.set(Closing::Ended);
                unsafe { SetTimer(Some(self.window), CLOSED, 1000, None) };
                return;
            }
            Closing::Asked | Closing::Ended if hidden.is_empty() => (Closing::ObsStays, "OBS is still open. Quitting it can break a recording."),
            Closing::Ended | Closing::ObsEnded => (Closing::No, "Could not close it. Please close it yourself."),
            _ => return,
        };
        self.closing.set(next);
        *self.error.borrow_mut() = error.into();
    }

    fn look_for_copies(&self) {
        self.copies.replace(self.clips.borrow().iter().map(|c| !is_shot(c) && crate::small::copy_name(c).exists()).collect());
    }

    fn look_for_clips(&self) {
        let output = self.original.borrow().output.clone();
        let all = if self.page.get() == SCREENSHOTS { crate::small::screenshots(&output) } else { crate::small::clips(&output) };
        let mut games: Vec<String> = Vec::new();
        for game in all.iter().filter_map(|c| game_of(&c.0, &output)) {
            if !games.contains(&game) {
                games.push(game);
            }
        }
        let mut game = self.game.borrow_mut();
        // Its last clip may be gone.
        if !games.contains(&game) {
            game.clear();
        }
        let query = self.clip_search.borrow().trim().to_lowercase();
        let mut shown: Vec<_> = all
            .into_iter()
            .filter(|(path, _)| {
                let g = game_of(path, &output);
                let game_ok = game.is_empty() || g.as_ref() == Some(&*game);
                if !game_ok || query.is_empty() {
                    return game_ok;
                }
                let stem = path.file_stem().unwrap_or_default().to_string_lossy().to_lowercase();
                stem.contains(&query) || g.is_some_and(|n| n.to_lowercase().contains(&query))
            })
            .collect();
        match self.clip_sort.get() {
            1 => shown.reverse(),
            2 => shown.sort_by(|a, b| b.1.cmp(&a.1)),
            _ => {}
        }
        let (clips, sizes) = shown.into_iter().unzip();
        drop(game);
        self.clips.replace(clips);
        self.clip_sizes.replace(sizes);
        self.games.replace(games);
        self.look_for_copies();
        // The list may have moved.
        self.deleting.set(None);
        self.scroll_to(self.scroll.get());
    }

    fn scroll_to(&self, scroll: i32) {
        if !self.gallery() {
            return;
        }
        let at = self.layout();
        let clips = self.clips.borrow();
        self.scroll.set(scroll.clamp(0, at.max_scroll(clips.len())));
        let at = self.layout();
        // One row more at both sides, so scrolling shows them right away.
        let near = -at.card_size().1..at.bottom() + at.card_size().1;
        let near: Vec<_> = clips.iter().enumerate().filter(|(n, _)| near.contains(&at.card(*n)[1])).map(|(_, c)| c.clone()).collect();
        self.make_pictures(&near);
        self.redraw();
    }

    /// Makes the missing pictures on a thread of its own, because a sleeping drive takes seconds to wake up.
    fn make_pictures(&self, clips: &[PathBuf]) {
        let mut pictures = self.pictures.lock().unwrap();
        pictures.retain(|p| clips.contains(&p.0));
        let missing: Vec<_> = clips.iter().filter(|c| !pictures.iter().any(|p| p.0 == **c)).cloned().collect();
        if missing.is_empty() {
            return;
        }
        pictures.extend(missing.iter().map(|c| (c.clone(), None)));
        let (pictures, window, dpi) = (self.pictures.clone(), self.window.0 as usize, self.dpi.get());
        std::thread::spawn(move || unsafe {
            let ready = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
            for clip in missing {
                // Only this thread is left when the window has closed.
                if Arc::strong_count(&pictures) == 1 {
                    break;
                }
                let made = picture(&clip, dpi);
                let mut pictures = pictures.lock().unwrap();
                match made {
                    Ok(made) => {
                        if let Some(p) = pictures.iter_mut().find(|p| p.0 == clip) {
                            p.1 = Some(made);
                        }
                    }
                    // Tried again the next time, since a clip may still be being written.
                    Err(_) => pictures.retain(|p| p.0 != clip),
                }
                drop(pictures);
                let _ = InvalidateRect(Some(HWND(window as _)), None, false);
            }
            if ready {
                CoUninitialize();
            }
        });
    }

    /// Looks for a new version, or downloads the one that was found. On a thread, because it takes seconds.
    fn update(&self) {
        let mut news = self.news.lock().unwrap();
        let release = match &news.0 {
            News::Unknown => None,
            // The app starts again after an update.
            News::Ready(_) if self.changed() => {
                news.1 = "Save or cancel your changes first.".into();
                return;
            }
            News::Ready(r) => Some(r.clone()),
            _ => return,
        };
        *news = (if release.is_some() { News::Fetching } else { News::Looking }, String::new());
        let (news, window) = (self.news.clone(), self.window.0 as usize);
        std::thread::spawn(move || {
            let window = Some(HWND(window as _));
            let result = match &release {
                None => update::look().map(|found| found.map_or(News::Newest, News::Ready)),
                Some(r) => update::fetch(r).map(|()| News::Fetching),
            };
            let fetched = release.is_some() && result.is_ok();
            *news.lock().unwrap() = result.map_or_else(
                |e| {
                    crate::log(&format!("Update: {e}"));
                    let what = if release.is_some() { "update. Try again, or get it from the GitHub page." } else { "check. Is the internet working?" };
                    (release.map_or(News::Unknown, News::Ready), format!("Could not {what}"))
                },
                |news| (news, String::new()),
            );
            unsafe {
                if fetched {
                    let _ = PostMessageW(window, WM_FETCHED, WPARAM(0), LPARAM(0));
                }
                let _ = InvalidateRect(window, None, false);
            }
        });
    }

    /// Puts the downloaded version in place and starts it.
    fn install(&self) {
        match update::install() {
            Ok(()) => crate::restart_updated(),
            Err(e) => {
                crate::log(&format!("Update: {e}"));
                *self.news.lock().unwrap() = (News::Unknown, "Could not replace Crust.exe in its folder.".into());
                self.redraw();
            }
        }
    }

    /// Updates the live clipping banner state. Returns true only when something changed.
    fn refresh_live(&self) -> bool {
        let mut changed = false;
        let state = (crate::IS_ON.load(Ordering::Relaxed), crate::IS_RECORDING.load(Ordering::Relaxed));
        if self.live_state.replace(state) != state {
            changed = true;
        }
        let found = if state.0 { crate::game::active() } else { None };
        let same_game = match (self.active_game.borrow().as_ref(), found.as_ref()) {
            (Some(old), Some((_, name, exe))) => old.name == *name && old.exe == *exe,
            (None, None) => true,
            _ => false,
        };
        if !same_game {
            let banner = found.map(|(hwnd, name, exe)| GameBanner::new(hwnd, name, exe, self.dpi.get()));
            let need_fetch = banner.as_ref().filter(|b| b.art_path.is_none()).map(|b| (b.name.clone(), b.exe.clone()));
            self.active_game.replace(banner);
            if let Some((name, exe)) = need_fetch {
                let slot = self.fetched_banner.clone();
                let window = self.window.0 as usize;
                std::thread::spawn(move || {
                    let path = fetch_official_banner(&name, exe.as_deref());
                    *slot.lock().unwrap() = Some((name, path));
                    let _ = unsafe { InvalidateRect(Some(HWND(window as _)), None, false) };
                });
            }
            changed = true;
        }
        if let Some((name, Some(path))) = self.fetched_banner.lock().unwrap().take()
            && let Some(g) = self.active_game.borrow_mut().as_mut()
            && g.name == name
        {
            g.set_art(path, self.dpi.get());
            changed = true;
        }
        changed
    }

    fn redraw(&self) {
        let _ = unsafe { InvalidateRect(Some(self.window), None, false) };
    }

    /// Only how far the clip was played, because the whole window takes too long to do that often.
    fn redraw_played(&self) {
        self.cover();
        let [l, _, r, b] = self.layout().trim_box();
        let [left, top, right, bottom] = [l, b + 8, r, b + 164].map(|n| n * self.dpi.get() / 96);
        let _ = unsafe { InvalidateRect(Some(self.window), Some(&RECT { left, top, right, bottom }), false) };
    }

    /// Puts the clip that is played where its picture is.
    fn cover(&self) {
        let area = self.layout().trim_box().map(|n| n * self.dpi.get() / 96);
        if let Some(t) = &mut *self.trim.borrow_mut() {
            t.cover(self.window, area, 7 * self.dpi.get() / 96);
        }
    }

    fn paint(&self) {
        if let Some((name, Some(path))) = self.fetched_banner.lock().unwrap().take()
            && let Some(g) = self.active_game.borrow_mut().as_mut()
            && g.name == name
        {
            g.set_art(path, self.dpi.get());
        }
        unsafe {
            let mut paint = PAINTSTRUCT::default();
            let screen = BeginPaint(self.window, &mut paint);
            let area = paint.rcPaint;
            let (wide, high) = (area.right - area.left, area.bottom - area.top);
            // Drawn off screen first, so it does not flicker.
            let (width, height) = self.size.get();
            let dc = CreateCompatibleDC(Some(screen));
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut pixels = std::ptr::null_mut();
            let Ok(bitmap) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut pixels, None, 0) else {
                let _ = DeleteDC(dc);
                let _ = EndPaint(self.window, &paint);
                return;
            };
            let old = SelectObject(dc, bitmap.into());
            SetBkMode(dc, TRANSPARENT);
            let old_font = SelectObject(dc, self.fonts.get()[0].into());
            IntersectClipRect(dc, area.left, area.top, area.right, area.bottom);
            let mut graphics = std::ptr::null_mut();
            GdipCreateFromHDC(dc, &mut graphics);
            GdipSetClipRectI(graphics, area.left, area.top, wide, high, CombineModeReplace);
            GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias);
            GdipSetInterpolationMode(graphics, InterpolationModeHighQualityBicubic);
            Painter { form: self, at: self.layout(), dc, graphics }.paint();
            GdipDeleteGraphics(graphics);
            if self.glass {
                let _ = GdiFlush();
                let (pictures, radius) = (self.picture_areas(), 7 * self.dpi.get() / 96);
                let pixels = std::slice::from_raw_parts_mut(pixels as *mut u32, (width * height) as usize);
                crate::glass::soften(pixels, width as usize, &area, |y| {
                    let here: Vec<_> = pictures.iter().filter(|(rows, _)| rows.contains(&y)).map(|(_, p)| *p).collect();
                    move |x| here.iter().any(|p| (p.left..p.right).contains(&x) && inside(p, radius, x, y))
                });
            }
            let _ = BitBlt(screen, area.left, area.top, wide, high, Some(dc), area.left, area.top, SRCCOPY);
            SelectObject(dc, old_font);
            SelectObject(dc, old);
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(dc);
            let _ = EndPaint(self.window, &paint);
        }
    }

    /// Where pictures of clips (and the sidebar game banner) are in pixels, with the rows that are visible.
    /// Their dark parts must not let the blur through.
    fn picture_areas(&self) -> Vec<(std::ops::Range<i32>, RECT)> {
        let at = self.layout();
        let px = |n: i32| n * self.dpi.get() / 96;
        let mut out = Vec::new();
        if at.banner && self.active_game.borrow().as_ref().is_some_and(|g| g.bitmap.is_some()) {
            let r = RECT { left: 0, top: 0, right: px(SIDE_WIDTH - 1), bottom: px(BANNER_H - 12) };
            out.push((r.top..r.bottom, r));
        }
        if !self.gallery() {
            return out;
        }
        if self.trim.borrow().is_some() {
            let [l, t, r, b] = at.trim_box().map(px);
            out.push((t..b, RECT { left: l, top: t, right: r, bottom: b }));
            return out;
        }
        let cards = (0..self.clips.borrow().len()).map(|n| at.card(n));
        let areas = cards.map(|[l, t, r, b]| {
            let bottom = b - CAPTION;
            (px(t.max(CLIPS_BAR_BOTTOM))..px(bottom.min(at.bottom())), RECT { left: px(l), top: px(t), right: px(r), bottom: px(bottom) })
        });
        out.extend(areas.filter(|a| !a.0.is_empty()));
        out
    }

    /// Mouse position in unscaled units.
    fn point(&self, lparam: LPARAM) -> (i32, i32) {
        let (x, y) = (lparam.0 as i16 as i32, (lparam.0 >> 16) as i16 as i32);
        (x * 96 / self.dpi.get(), y * 96 / self.dpi.get())
    }

    fn mouse_down(&self, (x, y): (i32, i32)) {
        self.keyboard.set(false);
        self.rest_on(None);
        self.listening.set(None);
        // What is under the mouse now, because an error or Save may appear.
        let hit = self.hit((x, y));
        if hit.map(|h| h.0) != Some(ClipSearch) {
            self.searching.set(false);
        }
        if !self.finish_typing() {
            return self.redraw();
        }
        self.focus.set(hit.map(|h| h.0));
        self.redraw();
        if hit.is_none() {
            self.sure.set(false);
            self.deleting.set(None);
        }
        match hit {
            Some((item @ (Length | Bitrate | MicVolume | PcVolume | DiscordVolume | OwnVolume), _)) => {
                self.dragging.set(Some(item));
                let track = self.layout().track(item);
                self.draft.borrow_mut().slide(item, x, track);
                unsafe { SetCapture(self.window) };
            }
            // It moves only when the mouse does.
            Some((item @ (TrimStart | TrimStop), [l, _, r, _])) => {
                self.grab.set(x - if item == TrimStart { r } else { l });
                self.dragging.set(Some(item));
                unsafe { SetCapture(self.window) };
            }
            Some((TrimSeek, _)) => {
                self.dragging.set(Some(TrimSeek));
                self.scrub_to(x);
                unsafe { SetCapture(self.window) };
            }
            Some((item @ (TrimGameVol | TrimMicVol), _)) => {
                self.dragging.set(Some(item));
                self.slide_trim_vol(item, x);
                unsafe { SetCapture(self.window) };
            }
            Some((item, _)) => self.press(item),
            None => {}
        }
    }

    /// Moves an end of the clip that is being trimmed.
    fn move_end(&self, item: Item, to: impl Fn(&trim::View) -> i64) {
        if let Some(t) = &mut *self.trim.borrow_mut() {
            let time = to(&t.view.lock().unwrap());
            t.go(if item == TrimStart { End::Start } else { End::Stop }, time);
        }
    }

    fn scrub_to(&self, x: i32) {
        let (l, r) = self.layout().cut_bounds();
        if let Some(t) = &mut *self.trim.borrow_mut() {
            let len = t.view.lock().unwrap().length;
            if len > 0 {
                let time = ((x - l).clamp(0, (r - l).max(1)) as i64 * len) / (r - l).max(1) as i64;
                t.seek(time);
            }
        }
    }

    fn slide_trim_vol(&self, item: Item, x: i32) {
        let [l, _, r, _] = self.layout().area(item);
        let (vl, vr) = (l + 4, r - 4);
        let part = ((x - vl) as f32 / (vr - vl).max(1) as f32).clamp(0.0, 1.0);
        let vol = ((part * 200.0).round() as u32 / 5) * 5;
        if let Some(t) = &mut *self.trim.borrow_mut() {
            if item == TrimGameVol {
                t.game_volume = vol;
                t.game_muted = false;
            } else {
                t.mic_volume = vol;
                t.mic_muted = false;
            }
            t.sync_preview_volume();
        }
    }

    /// Double-clicking a volume slider resets it to 100%; other controls still treat it as a normal click.
    fn double_click(&self, point: (i32, i32)) {
        match self.hit(point).map(|h| h.0) {
            Some(TrimGameVol) => {
                if let Some(t) = &mut *self.trim.borrow_mut() {
                    t.game_volume = 100;
                    t.game_muted = false;
                    t.sync_preview_volume();
                }
                self.redraw();
            }
            Some(TrimMicVol) => {
                if let Some(t) = &mut *self.trim.borrow_mut() {
                    t.mic_volume = 100;
                    t.mic_muted = false;
                    t.sync_preview_volume();
                }
                self.redraw();
            }
            Some(item @ (MicVolume | PcVolume | DiscordVolume | OwnVolume)) => {
                let mut draft = self.draft.borrow_mut();
                match item {
                    MicVolume if draft.config.mic => draft.config.mic_volume = 100,
                    PcVolume if draft.config.pc_sound => draft.config.pc_volume = 100,
                    DiscordVolume if draft.config.discord_heard() => draft.config.discord_volume = 100,
                    OwnVolume => draft.config.own_volume = 100,
                    _ => {}
                }
                drop(draft);
                self.redraw();
            }
            _ => self.mouse_down(point),
        }
    }

    fn mouse_move(&self, (x, y): (i32, i32)) {
        if let Some(item @ (TrimStart | TrimStop)) = self.dragging.get() {
            let (l, r) = self.layout().cut_bounds();
            if let Some(t) = &*self.trim.borrow() {
                t.view.lock().unwrap().held = true;
            }
            self.move_end(item, |v| (x - self.grab.get() - l) as i64 * v.length / (r - l) as i64);
            return self.redraw();
        }
        if self.dragging.get() == Some(TrimSeek) {
            self.scrub_to(x);
            return self.redraw();
        }
        if let Some(item @ (TrimGameVol | TrimMicVol)) = self.dragging.get() {
            self.slide_trim_vol(item, x);
            return self.redraw();
        }
        if let Some(item) = self.dragging.get() {
            let track = self.layout().track(item);
            self.draft.borrow_mut().slide(item, x, track);
            if item == MicVolume {
                self.sync_mic_meter();
            }
            return self.redraw();
        }
        let hover = self.hit((x, y)).map(|h| h.0);
        if self.hover.replace(hover) != hover {
            if self.gallery() {
                // One may have been finished meanwhile.
                self.look_for_copies();
            }
            self.redraw();
        }
        self.rest_on(self.name_at((x, y)));
        // Asks for WM_MOUSELEAVE.
        let mut track = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: self.window, dwHoverTime: 0 };
        let _ = unsafe { TrackMouseEvent(&mut track) };
    }

    fn mouse_up(&self) {
        if let Some(item) = self.dragging.take() {
            let _ = unsafe { ReleaseCapture() };
            if matches!(item, TrimStart | TrimStop)
                && let Some(t) = &mut *self.trim.borrow_mut()
            {
                t.let_go();
            }
            if item == OwnVolume {
                // Lets the user hear how loud it is now.
                let volume = self.draft.borrow().config.own_volume;
                std::thread::spawn(move || crate::sound::play(crate::sound::SAVED, volume));
            }
        }
    }

    fn press(&self, item: Item) {
        // Anything but the same clip's bin is a no.
        let (deleting, sure) = (self.deleting.take(), self.sure.take());
        match item {
            Select => {
                self.error.borrow_mut().clear();
                self.chosen.replace(Some(Vec::new()));
                self.focus.set(None);
                self.hover.set(None);
            }
            SelectAll => {
                let clips = self.clips.borrow();
                if let Some(chosen) = &mut *self.chosen.borrow_mut() {
                    *chosen = if chosen.len() < clips.len() { clips.clone() } else { Vec::new() };
                }
            }
            SelectStop => self.stop_choosing(),
            DeleteSelected if sure => {
                let chosen = self.chosen.take().unwrap_or_default();
                // One that is open doesn't keep the others.
                let kept = chosen.iter().filter(|c| delete(&files_of(c)).is_err()).count();
                if kept > 0 {
                    *self.error.borrow_mut() = format!("Could not delete {kept} of {}. Close them in other apps and try again.", chosen.len());
                }
                self.stop_choosing();
                self.look_for_clips();
            }
            DeleteSelected => self.sure.set(self.chosen.borrow().as_ref().is_some_and(|c| !c.is_empty())),
            Play(n) if self.chosen.borrow().is_some() => {
                let clip = self.clips.borrow()[n].clone();
                if let Some(chosen) = &mut *self.chosen.borrow_mut() {
                    match chosen.iter().position(|c| *c == clip) {
                        Some(at) => drop(chosen.remove(at)),
                        None => chosen.push(clip),
                    }
                }
            }
            Delete(n) if deleting == Some(n) => {
                let clip = self.clips.borrow()[n].clone();
                *self.error.borrow_mut() = delete(&files_of(&clip)).err().unwrap_or_default();
                self.look_for_clips();
                self.focus.set(None);
            }
            Delete(n) => self.deleting.set(Some(n)),
            // No need to ask, because another one can be made.
            DeleteCopy(n) => {
                let copy = crate::small::copy_name(&self.clips.borrow()[n]);
                *self.error.borrow_mut() = delete(&[copy]).err().unwrap_or_default();
                self.look_for_copies();
                self.hover.set(None);
                self.focus.set(None);
            }
            Minimize => {
                let _ = unsafe { ShowWindow(self.window, SW_MINIMIZE) };
            }
            Maximize => {
                let to = if unsafe { IsZoomed(self.window) }.as_bool() { SW_RESTORE } else { SW_MAXIMIZE };
                let _ = unsafe { ShowWindow(self.window, to) };
                // The button moved away from the mouse.
                self.hover.set(None);
            }
            Close => self.close(),
            // Back to what is saved. The window stays open, like after saving.
            Cancel => {
                self.draft.borrow_mut().config = self.original.borrow().clone();
                self.error.borrow_mut().clear();
                self.news.lock().unwrap().1.clear();
                // The button is gone now.
                self.focus.set(None);
                self.hover.set(None);
            }
            Save => self.save(),
            Trim(n) => {
                let clip = self.clips.borrow()[n].clone();
                let [l, t, r, b] = self.layout().trim_box().map(|n| n * self.dpi.get() / 96);
                self.trim.replace(Some(Trimmer::new(clip, self.window, [r - l, b - t])));
                self.focus.set(None);
                self.hover.set(None);
            }
            TrimPlay | TrimToggle => {
                if let Some(t) = &mut *self.trim.borrow_mut() {
                    t.play();
                }
            }
            TrimPrev | TrimNext => {
                let target = {
                    let clips = self.clips.borrow();
                    let cur = self.trim.borrow().as_ref().map(|t| t.clip.clone());
                    cur.and_then(|c| clips.iter().position(|p| *p == c)).and_then(|i| {
                        let next = if item == TrimPrev { i.checked_sub(1)? } else { i + 1 };
                        clips.get(next).cloned()
                    })
                };
                if let Some(clip) = target {
                    self.renaming.replace(None);
                    let [l, t, r, b] = self.layout().trim_box().map(|n| n * self.dpi.get() / 96);
                    self.trim.replace(Some(Trimmer::new(clip, self.window, [r - l, b - t])));
                }
            }
            TrimReveal => {
                if let Some(t) = &*self.trim.borrow() {
                    use std::os::windows::process::CommandExt;
                    let _ = std::process::Command::new("explorer").raw_arg(format!("/select,\"{}\"", t.clip.display())).spawn();
                }
            }
            TrimRename => {
                if let Some(t) = &*self.trim.borrow() {
                    let stem = t.clip.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                    self.renaming.replace(Some(stem));
                }
            }
            TrimReplace => {
                if let Some(t) = &mut *self.trim.borrow_mut() {
                    t.replace = !t.replace;
                }
            }
            TrimBack5 => {
                if let Some(t) = &mut *self.trim.borrow_mut() {
                    t.jump(-5 * SECOND);
                }
            }
            TrimFwd5 => {
                if let Some(t) = &mut *self.trim.borrow_mut() {
                    t.jump(5 * SECOND);
                }
            }
            TrimGameMute => {
                if let Some(t) = &mut *self.trim.borrow_mut() {
                    t.game_muted = !t.game_muted;
                    t.sync_preview_volume();
                }
            }
            TrimMicMute => {
                if let Some(t) = &mut *self.trim.borrow_mut() {
                    t.mic_muted = !t.mic_muted;
                    t.sync_preview_volume();
                }
            }
            TrimDiscord => {
                let args = self.trim.borrow().as_ref().map(Trimmer::discord_args);
                if let Some(args) = args {
                    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
                    if let Err(e) = crate::start_again(&refs) {
                        *self.error.borrow_mut() = e;
                    }
                }
            }
            TrimBack => self.stop_trimming(),
            TrimSave => {
                let args = self.trim.borrow().as_ref().and_then(Trimmer::export_args);
                if let Some(args) = args {
                    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
                    *self.error.borrow_mut() = crate::start_again(&refs).err().unwrap_or_default();
                    self.stop_trimming();
                }
            }
            Page(n) => {
                self.stop_trimming();
                self.stop_choosing();
                self.searching.set(false);
                self.page.set(n);
                if n == RECORDING {
                    self.look_for_monitors();
                }
                if n == SOUND {
                    self.look_for_sound_devices();
                }
                if n == APP {
                    self.look_for_others();
                }
                if self.gallery() {
                    self.scroll.set(0);
                    self.look_for_clips();
                }
            }
            Play(n) => {
                let clip = self.clips.borrow()[n].clone();
                let opened = crate::open(&clip);
                *self.error.borrow_mut() = if opened { String::new() } else { "Windows could not open this clip. Click Trim to watch it here.".into() };
            }
            ForDiscord(n) => {
                let clip = self.clips.borrow()[n].display().to_string();
                if let Err(e) = crate::start_again(&["small", &clip]) {
                    *self.error.borrow_mut() = e;
                }
            }
            Folder => {
                let folder = self.original.borrow().output.clone();
                let _ = std::fs::create_dir_all(&folder);
                crate::open(&folder);
            }
            Browse => {
                let current = self.draft.borrow().config.output.clone();
                // An error here also means the user pressed Cancel.
                if let Ok(folder) = pick_folder(self.window, &current) {
                    self.draft.borrow_mut().config.output = folder;
                }
            }
            SaveKey | RecordKey | OnOffKey | DiscordKey | MicKey | ShotKey => {
                self.error.borrow_mut().clear();
                self.listening.set(Some(item));
            }
            MicDevice if !self.draft.borrow().config.mic => {}
            PcDevice if !self.draft.borrow().config.pc_sound => {}
            MicFile if !self.draft.borrow().config.mic => {}
            MicNoise if !self.draft.borrow().config.mic => {}
            Quality | Resolution | Rate | Source | Monitor | Storage | StorageLimit | DiscordFormat | Gpu | PcSound | MicDevice | PcDevice | MicFile | MicNoise => self.choose(item),
            Games => self.choose_game(),
            ClipSearch => self.searching.set(true),
            ClipSort => self.choose_sort(),
            Recorders => self.close_others(),
            Update => self.update(),
            Report => crate::report::open_page(),
            Log => crate::report::show_log(),
            Discord => drop(crate::open("https://discord.gg/sveQQ4zybB".as_ref())),
            Donate => drop(crate::open("https://ko-fi.com/kleowo".as_ref())),
            Hevc => {
                self.draft.borrow_mut().step(item, true);
                let missing = self.draft.borrow().config.hevc && !crate::encoder::opens_hevc();
                *self.error.borrow_mut() = if missing { "Windows can't open HEVC on this PC. First get HEVC Video Extensions from the Microsoft Store.".into() } else { String::new() };
            }
            _ => self.draft.borrow_mut().step(item, true),
        }
        self.sync_mic_meter();
        self.redraw();
    }

    fn stop_choosing(&self) {
        if self.gallery() {
            self.chosen.replace(None);
            self.focus.set(None);
            self.hover.set(None);
            // The bar at the bottom is gone, so the list may end earlier.
            self.scroll_to(self.scroll.get());
        }
    }

    /// Back to the list. The memory for its pictures is given back.
    fn stop_trimming(&self) {
        self.renaming.replace(None);
        if self.trim.take().is_some() {
            self.focus.set(None);
            self.hover.set(None);
            self.look_for_clips();
        }
    }

    /// Takes over the size or clip name that is being typed. False when it can't be used.
    fn finish_typing(&self) -> bool {
        if let Some(name) = self.renaming.borrow().clone() {
            self.error.borrow_mut().clear();
            let result = self.trim.borrow_mut().as_mut().map(|t| t.rename(&name));
            match result {
                Some(Ok(new_path)) => {
                    self.renaming.replace(None);
                    let [l, t, r, b] = self.layout().trim_box().map(|n| n * self.dpi.get() / 96);
                    self.trim.replace(Some(Trimmer::new(new_path, self.window, [r - l, b - t])));
                    self.look_for_clips();
                    return true;
                }
                Some(Err(e)) => {
                    *self.error.borrow_mut() = e;
                    return false;
                }
                None => {
                    self.renaming.replace(None);
                    return true;
                }
            }
        }
        let Some(text) = self.typed.borrow().clone() else { return true };
        self.error.borrow_mut().clear();
        if !text.is_empty() {
            let Ok(size) = config::parse_size(&text) else {
                *self.error.borrow_mut() = "Type a width and height like 1440x1080: even numbers from 256 to 4096.".into();
                return false;
            };
            self.draft.borrow_mut().config.video_size = size;
        }
        self.typed.replace(None);
        true
    }

    fn type_letter(&self, letter: u32) {
        if let Some(text) = &mut *self.renaming.borrow_mut() {
            match char::from_u32(letter) {
                Some('\u{8}') => drop(text.pop()),
                Some(c) if !c.is_control() && !matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') && text.len() < 80 => {
                    text.push(c);
                }
                _ => return,
            }
            return self.redraw();
        }
        if self.searching.get() {
            let mut text = self.clip_search.borrow_mut();
            match char::from_u32(letter) {
                Some('\u{8}') => drop(text.pop()),
                Some(c) if !c.is_control() && text.len() < 60 => text.push(c),
                _ => return,
            }
            drop(text);
            self.scroll.set(0);
            self.look_for_clips();
            return;
        }
        if let Some(text) = &mut *self.typed.borrow_mut() {
            match char::from_u32(letter) {
                Some('\u{8}') => drop(text.pop()),
                Some(c @ '0'..='9') if text.len() < 9 => text.push(c),
                Some('x' | 'X' | '*' | ' ') if !text.is_empty() && !text.contains('x') => text.push('x'),
                _ => return,
            }
        }
        self.redraw();
    }

    fn key(&self, vk: VIRTUAL_KEY) {
        if self.renaming.borrow().is_some() {
            match vk {
                VK_ESCAPE => {
                    self.renaming.replace(None);
                    self.error.borrow_mut().clear();
                }
                VK_RETURN => drop(self.finish_typing()),
                _ => return,
            }
            return self.redraw();
        }
        if self.searching.get() {
            match vk {
                VK_ESCAPE => {
                    self.searching.set(false);
                    if !self.clip_search.borrow().is_empty() {
                        self.clip_search.borrow_mut().clear();
                        self.scroll.set(0);
                        self.look_for_clips();
                    } else {
                        self.redraw();
                    }
                }
                VK_RETURN => {
                    self.searching.set(false);
                    self.redraw();
                }
                _ => {}
            }
            return;
        }
        if self.typed.borrow().is_some() {
            match vk {
                VK_ESCAPE => {
                    self.typed.replace(None);
                    self.error.borrow_mut().clear();
                }
                VK_RETURN | VK_TAB => drop(self.finish_typing()),
                // The rest arrives as letters.
                _ => return,
            }
            return self.redraw();
        }
        if let Some(item) = self.listening.get() {
            return self.new_hotkey(item, vk);
        }
        let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
        match (vk, self.focus.get()) {
            (VK_ESCAPE, _) if self.trim.borrow().is_some() => self.stop_trimming(),
            (VK_ESCAPE, _) if self.chosen.borrow().is_some() => self.stop_choosing(),
            (VK_ESCAPE, _) => return self.close(),
            // shortcut: goes to the next keyframe only when that is within a second, like in Crust's own clips.
            (VK_LEFT, Some(TrimStart)) => self.move_end(TrimStart, |v| v.start - SECOND / 2),
            (VK_RIGHT, Some(TrimStart)) => self.move_end(TrimStart, |v| v.start + SECOND * 5 / 4),
            (VK_LEFT, Some(TrimStop)) => self.move_end(TrimStop, |v| v.stop - SECOND / 10),
            (VK_RIGHT, Some(TrimStop)) => self.move_end(TrimStop, |v| v.stop + SECOND / 10),
            (VK_LEFT, _) if self.trim.borrow().is_some() => return self.press(TrimBack5),
            (VK_RIGHT, _) if self.trim.borrow().is_some() => return self.press(TrimFwd5),
            (VK_I, _) if self.trim.borrow().is_some() => {
                if let Some(t) = &mut *self.trim.borrow_mut() {
                    let time = {
                        let v = t.view.lock().unwrap();
                        v.at.unwrap_or(v.start)
                    };
                    t.go(End::Start, time);
                    t.let_go();
                }
            }
            (VK_O, _) if self.trim.borrow().is_some() => {
                if let Some(t) = &mut *self.trim.borrow_mut() {
                    let time = {
                        let v = t.view.lock().unwrap();
                        v.at.unwrap_or(v.stop)
                    };
                    t.go(End::Stop, time);
                }
            }
            (VK_M, _) if self.trim.borrow().is_some() => return self.press(TrimGameMute),
            (VK_SPACE, None | Some(TrimPlay | TrimToggle | TrimSeek | TrimStart | TrimStop)) if self.trim.borrow().is_some() => return self.press(TrimPlay),
            (VK_RETURN, Some(TrimPlay | TrimToggle)) => return self.press(TrimPlay),
            (VK_TAB, focus) => {
                let items: Vec<_> = self.items().into_iter().map(|(i, _)| i).collect();
                let count = items.len();
                let at = focus.and_then(|f| items.iter().position(|i| *i == f));
                let at = match (at, down(VK_SHIFT)) {
                    (None, false) => 0,
                    (None, true) => count - 1,
                    (Some(n), false) => (n + 1) % count,
                    (Some(n), true) => (n + count - 1) % count,
                };
                self.focus.set(Some(items[at]));
                self.keyboard.set(true);
                if let item @ (Play(_) | Trim(_) | ForDiscord(_) | Delete(_) | DeleteCopy(_)) = items[at] {
                    // Scrolls to it.
                    let layout = self.layout();
                    let [_, t, _, b] = layout.area(item);
                    let by = (b + GAP - layout.bottom()).max(0).min(t - CLIPS_TOP) + (t - CLIPS_TOP).min(0);
                    self.scroll_to(layout.scroll + by);
                }
            }
            (VK_LEFT | VK_RIGHT, Some(item @ (Length | Quality | Source | Monitor | Resolution | Rate | Bitrate | MicVolume | PcVolume | DiscordVolume | OwnVolume | MicDevice | PcDevice | Storage | StorageLimit | DiscordFormat | Gpu | PcSound | MicFile | MicNoise))) => {
                self.draft.borrow_mut().step(item, vk == VK_RIGHT);
                self.sync_mic_meter();
            }
            (VK_SPACE | VK_RETURN, Some(item @ (Page(_) | Quality | Resolution | Storage | StorageLimit | DiscordFormat | Gpu | PcSound | Rate | Source | Monitor | MicDevice | PcDevice | Stretch | Hevc | Mouse | Mic | MicFile | MicNoise | DesktopFolder | TrimmedFolder | Startup | Auto | Status | Boost | SaveKey | RecordKey | OnOffKey | DiscordKey | MicKey | ShotKey | Browse | Recorders | Update | Report | Log | Discord | Donate | Play(_) | Trim(_) | TrimPrev | TrimNext | TrimReveal | TrimRename | TrimReplace | TrimBack5 | TrimToggle | TrimFwd5 | TrimGameMute | TrimMicMute | TrimDiscord | TrimSave | TrimBack | ForDiscord(_) | Delete(_) | DeleteCopy(_) | Select | SelectAll | SelectStop | DeleteSelected | Folder | Games | ClipSearch | ClipSort | Cancel | Minimize | Maximize | Close | Save))) => {
                return self.press(item);
            }
            (VK_RETURN, _) if self.trim.borrow().is_none() => return self.save(),
            _ => {}
        }
        self.redraw();
    }

    fn new_hotkey(&self, item: Item, vk: VIRTUAL_KEY) {
        // Wait for the main key while Ctrl, Alt, Shift or the Windows key is held.
        if matches!(vk, VK_CONTROL | VK_MENU | VK_SHIFT | VK_LWIN | VK_RWIN) {
            return;
        }
        let bit = |k: VIRTUAL_KEY, bit: u32| if unsafe { GetKeyState(k.0 as i32) } < 0 { bit } else { 0 };
        if vk != VK_ESCAPE {
            match config::hotkey_from(bit(VK_MENU, 1) | bit(VK_CONTROL, 2) | bit(VK_SHIFT, 4), vk.0 as u32) {
                Ok(key) => {
                    let warning = if key.takes_a_key() { format!("Crust takes {} for itself now. It won't work in games or for typing.", key.text) } else { String::new() };
                    let mut draft = self.draft.borrow_mut();
                    *match item {
                        SaveKey => &mut draft.config.save_key,
                        RecordKey => &mut draft.config.record_key,
                        DiscordKey => &mut draft.config.discord_key,
                        MicKey => &mut draft.config.mic_key,
                        ShotKey => &mut draft.config.shot_key,
                        _ => &mut draft.config.on_off_key,
                    } = key;
                    *self.error.borrow_mut() = warning;
                }
                // Keep listening, so another key can be tried right away.
                Err(e) => {
                    *self.error.borrow_mut() = e;
                    return self.redraw();
                }
            }
        }
        self.listening.set(None);
        self.redraw();
    }

    fn check(&self, c: &Config) -> std::result::Result<(), String> {
        // An error is shown on the page where it can be fixed.
        let page = self.page.replace(HOTKEYS);
        let keys = [&c.save_key, &c.record_key, &c.on_off_key, &c.discord_key, &c.shot_key, &c.mic_key];
        if (1..keys.len()).any(|i| keys[..i].contains(&keys[i])) {
            return Err("The hotkeys must be different from each other.".into());
        }
        // The last one is not taken without a microphone.
        for Hotkey { text, modifiers, vk } in keys.into_iter().take(if c.mic { 7 } else { 6 }) {
            // The app's own hotkeys are off while this window is open, so a failure means another app.
            unsafe {
                RegisterHotKey(Some(self.window), 1, HOT_KEY_MODIFIERS(*modifiers), *vk)
                    .map_err(|_| format!("{text} is already used by another app. Pick another."))?;
                let _ = UnregisterHotKey(Some(self.window), 1);
            }
        }
        self.page.set(APP);
        std::fs::create_dir_all(&c.output).map_err(|e| format!("Cannot use that folder: {e}"))?;
        self.page.set(page);
        Ok(())
    }

    fn save(&self) {
        let mut config = self.draft.borrow().config.clone();
        // Nothing changed, so there is no reason to clear the replay.
        if !self.changed() {
            return;
        }
        if let Some(size) = self.new_size(&config) {
            config.window_size = size;
        }
        // The hotkey may have changed it meanwhile. One that was just turned on should be heard.
        config.mic_muted = self.original.borrow().mic && MUTED.load(Ordering::Relaxed);
        match self.check(&config).and_then(|()| config::save(&self.file, &config)) {
            // The window stays open, so more can be changed.
            Ok(()) => {
                self.error.borrow_mut().clear();
                self.draft.borrow_mut().config = config.clone();
                self.original.replace(config);
                // The button is gone now.
                self.focus.set(None);
                self.hover.set(None);
                if self.gallery() {
                    self.look_for_clips();
                }
                (self.on_done)(true);
            }
            Err(e) => *self.error.borrow_mut() = e,
        }
        self.redraw();
    }

    /// The size to remember, if it changed. Filling the screen is not remembered, also when it is minimized from there.
    fn new_size(&self, c: &Config) -> Option<(u32, u32)> {
        let at = self.layout();
        let size = (at.width as u32, at.height as u32);
        (size != c.window_size && !unsafe { IsZoomed(self.window).as_bool() || IsIconic(self.window).as_bool() }).then_some(size)
    }

    /// Draws everything in the scale of another monitor, where Windows wants the window in `to`.
    fn rescale(&self, dpi: i32, to: RECT) {
        unsafe {
            let mut screen = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(MonitorFromRect(&to, MONITOR_DEFAULTTONEAREST), &mut screen);
            let desk = screen.rcWork;
            self.dpi.set(fitting(dpi, &desk));
            for f in self.fonts.replace(make_fonts(self.dpi.get())) {
                let _ = DeleteObject(f.into());
            }
            // Made again in the new size.
            self.pictures.lock().unwrap().clear();
            let (width, height) = ((to.right - to.left).min(desk.right - desk.left), (to.bottom - to.top).min(desk.bottom - desk.top));
            let _ = SetWindowPos(self.window, None, to.left, to.top, width, height, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        self.scroll_to(self.scroll.get());
        self.redraw();
    }

    fn close(&self) {
        if self.mic_meter.borrow_mut().take().is_some() {
            let _ = unsafe { KillTimer(Some(self.window), MIC_METER) };
        }
        // Only the size, so everything else in the file stays as it was.
        if let Ok(mut c) = config::load(&self.file, false) {
            if let Some(size) = self.new_size(&c) {
                c.window_size = size;
                let _ = config::save(&self.file, &c);
            }
        }
        FORM.set(None);
        unsafe {
            let _ = DestroyWindow(self.window);
            for f in self.fonts.get() {
                let _ = DeleteObject(f.into());
            }
            GdiplusShutdown(self.gdi_plus);
        }
        (self.on_done)(false);
    }
}

/// A clip and what belongs to it.
fn files_of(clip: &Path) -> Vec<PathBuf> {
    // A clip can have the same name as a screenshot, and keeps what belongs to it.
    if is_shot(clip) {
        return vec![clip.into()];
    }
    let [game, microphone] = crate::mp4::part_names(clip);
    vec![clip.into(), crate::small::copy_name(clip), game, microphone]
}

fn is_shot(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("png"))
}

/// Deletes the files that are there, for good. Stops at the first that can't be deleted, so a clip that is open keeps
/// what belongs to it.
fn delete(files: &[PathBuf]) -> std::result::Result<(), String> {
    for file in files.iter().filter(|f| f.exists()) {
        std::fs::remove_file(file).map_err(|_| "Could not delete it. Close it in other apps and try again.")?;
    }
    Ok(())
}

fn pick_folder(owner: HWND, current: &Path) -> Result<PathBuf> {
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL)?;
        dialog.SetOptions(dialog.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)?;
        if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(current), None) {
            let _ = dialog.SetFolder(&item);
        }
        dialog.Show(Some(owner))?;
        let name = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let text = name.to_string().unwrap_or_default();
        CoTaskMemFree(Some(name.0 as _));
        Ok(text.into())
    }
}

extern "system" fn on_message(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let default = || unsafe { DefWindowProcW(window, message, wparam, lparam) };
    match message {
        WM_NCCALCSIZE if wparam.0 != 0 => return LRESULT(0),
        // -1 keeps Windows from drawing the hidden frame.
        WM_NCACTIVATE => return unsafe { DefWindowProcW(window, message, wparam, LPARAM(-1)) },
        _ => {}
    }
    let Some(f) = form() else { return default() };
    match message {
        WM_PAINT => {
            f.cover();
            f.paint();
        }
        WM_PLAYS => f.redraw_played(),
        WM_ERASEBKGND => return LRESULT(1),
        WM_LBUTTONDOWN => f.mouse_down(f.point(lparam)),
        WM_LBUTTONDBLCLK => f.double_click(f.point(lparam)),
        WM_MOUSEMOVE => f.mouse_move(f.point(lparam)),
        WM_MOUSELEAVE => {
            f.hover.set(None);
            f.rest_on(None);
            f.redraw();
        }
        WM_MOUSEWHEEL => {
            f.hover.set(None);
            f.scroll_to(f.scroll.get() - (wparam.0 >> 16) as i16 as i32 * 80 / 120);
        }
        WM_TIMER if wparam.0 == LIVE => {
            if f.refresh_live() {
                f.redraw();
            }
        }
        WM_TIMER if wparam.0 == CLOSED => {
            let _ = unsafe { KillTimer(Some(window), CLOSED) };
            f.others_closed();
            f.redraw();
        }
        WM_TIMER if wparam.0 == MIC_METER => f.redraw_mic_meter(),
        WM_TIMER => {
            let _ = unsafe { KillTimer(Some(window), 1) };
            f.resting.set((f.resting.get().0, true));
            f.redraw();
        }
        WM_LBUTTONUP | WM_CAPTURECHANGED => f.mouse_up(),
        WM_CHAR => f.type_letter(wparam.0 as u32),
        WM_KEYDOWN => {
            f.rest_on(None);
            f.key(VIRTUAL_KEY(wparam.0 as u16))
        }
        // Alt combinations and F10 arrive here. Alt+F4 still closes the window otherwise.
        WM_SYSKEYDOWN if f.listening.get().is_some() => f.key(VIRTUAL_KEY(wparam.0 as u16)),
        WM_ACTIVATE => {
            let active = wparam.0 & 0xFFFF != 0;
            (f.on_active)(active);
            if active && f.refresh_live() {
                f.redraw();
            }
            // Something may have been plugged in meanwhile.
            if active && f.page.get() == RECORDING {
                f.look_for_monitors();
                f.redraw();
            }
            if active && f.page.get() == SOUND {
                f.look_for_sound_devices();
                f.redraw();
            }
            if active && f.page.get() == APP {
                f.look_for_others();
                f.redraw();
            }
            // A clip or screenshot may have been saved or deleted meanwhile.
            if active && f.gallery() {
                f.look_for_clips();
                f.redraw();
            }
            return default();
        }
        WM_KILLFOCUS => {
            f.listening.set(None);
            f.redraw();
        }
        WM_SIZE if wparam.0 as u32 != SIZE_MINIMIZED => {
            f.size.set((lparam.0 as u16 as i32, (lparam.0 >> 16) as u16 as i32));
            f.scroll_to(f.scroll.get());
            f.redraw();
        }
        WM_GETMINMAXINFO => {
            let limits = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
            limits.ptMinTrackSize = POINT { x: MIN.0 * f.dpi.get() / 96, y: MIN.1 * f.dpi.get() / 96 };
            // Without this a full window would cover the taskbar.
            let mut screen = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            if unsafe { GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &mut screen) }.as_bool() {
                let (all, work) = (screen.rcMonitor, screen.rcWork);
                limits.ptMaxPosition = POINT { x: work.left - all.left, y: work.top - all.top };
                limits.ptMaxSize = POINT { x: work.right - work.left, y: work.bottom - work.top };
            }
        }
        // The edges resize the window. The header moves it, except for its buttons.
        WM_NCHITTEST => {
            let mut corner = RECT::default();
            let _ = unsafe { GetWindowRect(window, &mut corner) };
            let (x, y) = (lparam.0 as i16 as i32 - corner.left, (lparam.0 >> 16) as i16 as i32 - corner.top);
            let full = unsafe { IsZoomed(window) }.as_bool();
            let edge = if full { 0 } else { EDGE * f.dpi.get() / 96 };
            let (left, right) = (x < edge, x >= corner.right - corner.left - edge);
            let (top, bottom) = (y < edge, y >= corner.bottom - corner.top - edge);
            let side = match (left, right, top, bottom) {
                (true, _, true, _) => HTTOPLEFT,
                (_, true, true, _) => HTTOPRIGHT,
                (true, _, _, true) => HTBOTTOMLEFT,
                (_, true, _, true) => HTBOTTOMRIGHT,
                (true, ..) => HTLEFT,
                (_, true, ..) => HTRIGHT,
                (_, _, true, _) => HTTOP,
                (_, _, _, true) => HTBOTTOM,
                _ => 0,
            };
            if side != 0 {
                return LRESULT(side as isize);
            }
            let point = (x * 96 / f.dpi.get(), y * 96 / f.dpi.get());
            let header = point.1 < HEADER_HEIGHT && f.hit(point).is_none();
            return LRESULT(if header { HTCAPTION } else { HTCLIENT } as isize);
        }
        // It is on a monitor with another scale now.
        WM_DPICHANGED => f.rescale(wparam.0 as u16 as i32, unsafe { *(lparam.0 as *const RECT) }),
        WM_FETCHED => f.install(),
        WM_TRIMMED if f.page.get() == CLIPS => f.look_for_clips(),
        WM_CLOSE => f.close(),
        _ => return default(),
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clips_have_a_game_and_a_size() {
        let folder = Path::new("D:\\Clips");
        assert_eq!(game_of(Path::new("D:\\Clips\\VALORANT\\a.mp4"), folder), Some("VALORANT".into()));
        assert_eq!(game_of(Path::new("D:\\Clips\\VALORANT\\Trimmed\\a trimmed.mp4"), folder), Some("VALORANT".into()));
        assert_eq!(game_of(Path::new("D:\\Clips\\Trimmed\\a trimmed.mp4"), folder), None);
        assert_eq!(game_of(Path::new("D:\\Clips\\a.mp4"), folder), None);
        assert_eq!([300_000, 50 << 20, 1500 << 20].map(file_size), ["1 MB", "50 MB", "1.5 GB"]);
    }

    #[test]
    fn round_corners_are_cut_off() {
        let area = RECT { left: 10, top: 10, right: 50, bottom: 40 };
        for (x, y) in [(10, 10), (49, 10), (10, 39), (49, 39)] {
            assert!(!inside(&area, 7, x, y));
        }
        for (x, y) in [(10, 20), (30, 10), (49, 25), (13, 13), (30, 39)] {
            assert!(inside(&area, 7, x, y));
        }
    }

    #[test]
    fn deleting_a_screenshot_keeps_the_clip_with_its_name() {
        let shot = Path::new(r"C:\Clips\PUBG\PUBG 2027-01-01 10-00-00.png");
        assert_eq!(files_of(shot), [shot]);
        assert_eq!(files_of(&shot.with_extension("mp4")).len(), 4);
    }

    #[test]
    fn every_setting_is_explained_at_its_own_name() {
        for (width, height) in [MIN, (WIDTH, HEIGHT), (1400, 900)] {
            let at = Layout { width, height, scroll: 0, footer: false, shots: false, banner: false, cut: (0.0, 1.0) };
            for page in [RECORDING, SOUND, HOTKEYS, APP, HELP] {
                let items: Vec<_> = ITEMS.iter().filter(|(i, p, _)| *p == page && !matches!(i, Update | Monitor)).map(|i| i.0).collect();
                let areas: Vec<_> = items.iter().flat_map(|i| [at.name_area(*i), at.area(*i)]).collect();
                assert!(items.iter().all(|i| about(*i).is_some()));
                for (n, a) in areas.iter().enumerate() {
                    assert!(a[0] < a[2] && a[1] < a[3], "{:?}", items[n / 2]);
                    for b in &areas[..n] {
                        assert!(a[0] >= b[2] || b[0] >= a[2] || a[1] >= b[3] || b[1] >= a[3], "{:?} overlaps", items[n / 2]);
                    }
                }
            }
        }
    }

    const NORMAL: Layout = Layout { width: WIDTH, height: HEIGHT, scroll: 0, footer: true, shots: false, banner: false, cut: (0.0, 1.0) };

    #[test]
    fn banner_keys_normalize_game_titles() {
        assert_eq!(banner_display_name("Minecraft 1.21.4"), "Minecraft");
        assert_eq!(banner_display_name("Counter-Strike 2"), "Counter-Strike 2");
        assert_eq!(banner_key("VALORANT"), "valorant");
        assert_eq!(banner_key("Minecraft 1.21.4"), "minecraft");
        assert_eq!(banner_key("Minecraft 26.3"), "minecraft");
        assert_eq!(banner_key("Counter-Strike 2"), "counter-strike 2");
    }

    #[test]
    fn clip_names_split_into_game_and_time() {
        let read = |name| name_and_time(name, (2027, 1, 1));
        assert_eq!(read("My Game 2027-01-01 08-36-38"), Some(("My Game", "Today  08:36".into())));
        assert_eq!(read("My Game 2026-12-31 08-36-38"), Some(("My Game", "Yesterday  08:36".into())));
        assert_eq!(read("My Game 2026-12-28 08-36-38"), Some(("My Game", "Dec 28, 2026  08:36".into())));
        assert_eq!(read("My Game 2026-12-28 08-36-38 trimmed"), Some(("My Game", "Trimmed  Dec 28".into())));
        assert_eq!(read("My Game 2027-01-01 08-36-38 trimmed (2)"), Some(("My Game", "Trimmed  Today".into())));
        for renamed in ["my best ace", "ace", "a 2026-00-10 08-36-38", "a 2026-13-10 08-36-38", "a b-c-d 1-2-3", ""] {
            assert_eq!(read(renamed), None, "{renamed}");
        }
        assert_eq!(days((2028, 3, 1)) - days((2028, 2, 28)), 2);
        assert_eq!(days((2027, 3, 1)) - days((2027, 2, 28)), 1);
    }

    fn draft() -> Draft {
        let key = |vk| config::hotkey_from(2, vk).unwrap();
        Draft::new(&Config {
            replay_seconds: 60,
            bitrate_mbps: 26,
            fps: Some(60),
            monitor: String::new(),
            video_size: Some((1920, 1080)),
            stretch: true,
            hevc: false,
            discord_hevc: false,
            mouse: true,
            drive: false,
            pc_sound: true,
            game_only: false,
            pc_volume: 100,
            mic: false,
            mic_muted: false,
            mic_volume: 100,
            mic_device: String::new(),
            output_device: String::new(),
            apart: Apart::No,
            mic_noise: Noise::Off,
            discord_sound: false,
            discord_volume: 100,
            discord_status: false,
            boost: true,
            gpu: GpuMode::Auto,
            quality: 0,
            own_volume: 100,
            save_key: key(0x46),
            record_key: key(0x78),
            on_off_key: key(0x77),
            discord_key: key(0x76),
            mic_key: key(0x75),
            shot_key: key(0x7A),
            autostart: false,
            autostart_on: false,
            auto_on_off: false,
            output: "X:\\clips".into(),
            desktop_folder: false,
            trimmed_folder: false,
            max_storage_gb: 0,
            window_size: (620, 684),
        })
    }

    #[test]
    fn arrows_go_to_the_nearest_choice_and_stop_at_the_ends() {
        let mut d = draft();
        assert_eq!(d.label(Quality), "Custom");
        d.step(Quality, true);
        assert_eq!((d.config.bitrate_mbps, d.label(Quality)), (28, "High".into()));
        d.step(Quality, false);
        assert_eq!(d.config.bitrate_mbps, 20);
        for _ in 0..5 {
            d.step(Rate, true);
        }
        assert_eq!(d.config.fps, None);
        d.step(Rate, false);
        assert_eq!(d.config.fps, Some(240));
    }

    #[test]
    fn resolutions_run_from_in_game_to_4k() {
        let mut d = draft();
        d.config.video_size = None;
        let mut names = vec![d.label(Resolution)];
        for _ in 0..6 {
            d.step(Resolution, true);
            names.push(d.label(Resolution));
        }
        assert_eq!(names, ["In-game", "720p", "900p", "1080p", "1440p", "4K", "4K"]);
    }

    #[test]
    fn wide_screens_get_their_own_sizes() {
        assert_eq!(sizes((1568, 1080)), SIZES);
        let names: Vec<_> = sizes((3440, 1440)).into_iter().map(size_name).collect();
        assert_eq!(names, ["In-game", "720p", "900p", "1080p", "1440p", "1080p wide", "1440p wide", "4K"]);
        assert_eq!(sizes((5120, 1440)).len(), 7, "too wide for the encoder at 1440p");
    }

    #[test]
    fn stretch_works_with_every_fixed_size() {
        let mut d = draft();
        d.config.video_size = Some((3840, 2160));
        d.step(Stretch, true);
        assert!(!d.config.stretch);
        d.config.video_size = None;
        d.step(Stretch, true);
        assert!(!d.config.stretch, "not used with In-game");
    }

    #[test]
    fn sliders_stay_in_range() {
        let mut d = draft();
        for (item, range) in [(Length, config::SECONDS), (Bitrate, BITRATES)] {
            let (left, right) = NORMAL.track(item);
            for (x, value) in [(-500, range.start()), (left, range.start()), (right, range.end()), (9999, range.end())] {
                d.slide(item, x, (left, right));
                assert_eq!(if item == Length { d.config.replay_seconds } else { d.config.bitrate_mbps }, *value);
            }
        }
        d.slide(Length, 9999, (0, 100));
        d.step(Length, true);
        assert_eq!(d.label(Length), "20:00");
        let (left, right) = NORMAL.track(Length);
        for x in left..right {
            d.slide(Length, x, (left, right));
            assert_eq!(d.config.replay_seconds % 5, 0);
        }
    }

    #[test]
    fn microphones_start_with_the_windows_default() {
        let mut d = draft();
        d.microphones = vec![("1".into(), "One".into()), ("2".into(), "Two".into())];
        d.step(MicDevice, true);
        assert_eq!(d.label(MicDevice), "Windows default", "the microphone is off");
        d.config.mic = true;
        let names = [true, true, true, false, false, false].map(|up| {
            d.step(MicDevice, up);
            d.label(MicDevice)
        });
        assert_eq!(names, ["One", "Two", "Two", "One", "Windows default", "Windows default"]);
        d.config.mic_device = "gone".into();
        assert_eq!(d.label(MicDevice), "Not plugged in");
        d.step(MicDevice, true);
        assert_eq!(d.label(MicDevice), "One");
    }

    #[test]
    fn pc_sound_goes_from_everything_to_off() {
        let mut d = draft();
        let seen = [true, true, true, true, false, false, false, false].map(|up| {
            d.step(PcSound, up);
            (d.label(PcSound), d.config.pc_sound, d.config.game_only)
        });
        let discord = ("Game + Discord".to_string(), true, true);
        let [all, game, off] = [("Everything".into(), true, false), ("Game only".into(), true, true), ("Off".into(), false, false)];
        assert_eq!(seen, [discord.clone(), game.clone(), off.clone(), off, game, discord, all.clone(), all]);
    }

    #[test]
    fn started_with_windows_it_waits_for_a_game_only_when_games_turn_it_on() {
        let mut d = draft();
        let seen = [Startup, Auto, Auto, Startup].map(|item| {
            d.step(item, true);
            (d.config.autostart, d.config.autostart_on)
        });
        assert_eq!((seen[0], seen[1], seen[2], seen[3].0), ((true, true), (true, false), (true, true), false));
    }

    #[test]
    fn pc_volume_needs_the_sound_of_the_pc() {
        let mut d = draft();
        d.config.pc_sound = false;
        d.slide(PcVolume, 0, (0, 100));
        assert_eq!(d.label(PcVolume), "100%", "nothing is recorded");
        d.config.pc_sound = true;
        d.slide(PcVolume, 9999, (0, 100));
        assert_eq!(d.label(PcVolume), "200%");
    }

    #[test]
    fn every_choice_of_a_list_can_be_picked() {
        let mut d = draft();
        for item in [Quality, Resolution, Storage, DiscordFormat, Gpu, PcSound, Rate, MicFile, MicNoise, Source, Monitor] {
            for (id, name) in d.choices(item).0.into_iter().filter(|c| c.0 != CUSTOM) {
                d.choose(item, &id);
                assert_eq!((d.label(item), d.choices(item).1), (name, id));
            }
        }
        d.choose(Quality, "Constant");
        assert_eq!((d.config.quality, d.config.bitrate_mbps), (23, 50), "the bit rate stays as the limit");
        d.choose(Quality, "High");
        assert_eq!((d.config.quality, d.config.bitrate_mbps), (0, 28));
        d.config.bitrate_mbps = 33;
        assert_eq!(d.choices(Quality).1, "Custom", "nothing is marked");
        d.config.video_size = Some((1440, 1080));
        assert_eq!((d.label(Resolution).as_str(), d.choices(Resolution).1.as_str()), ("1440 x 1080", CUSTOM));
    }

    #[test]
    fn an_open_clip_keeps_its_other_files() {
        use std::os::windows::fs::OpenOptionsExt;
        let files = ["clip", "copy", "missing"].map(|n| std::env::temp_dir().join(format!("crust-delete-{}-{n}", std::process::id())));
        for file in &files[..2] {
            std::fs::write(file, "x").unwrap();
        }
        let open = std::fs::OpenOptions::new().read(true).share_mode(0).open(&files[0]).unwrap();
        assert!(delete(&files).is_err());
        assert!(files[1].exists());
        drop(open);
        delete(&files).unwrap();
        assert!(files.iter().all(|f| !f.exists()));
    }

    #[test]
    fn lists_start_with_the_one_chosen_in_windows() {
        let mut d = draft();
        d.monitors = vec![("1".into(), "One".into())];
        let list = |all: &[(&str, &str)]| all.iter().map(|(id, name)| (id.to_string(), name.to_string())).collect::<Vec<_>>();
        assert_eq!((d.label(Source), d.choices(Monitor).0), ("Display".into(), list(&[("", "Whole screen")])));
        d.step(Source, true);
        assert_eq!((d.label(Source), d.choices(Monitor).0), ("Window".into(), list(&[(GAME, "Game detected")])));
        d.step(Source, false);
        d.monitors.push(("2".into(), "Two".into()));
        let (all, current) = d.choices(Monitor);
        assert_eq!(all, list(&[("", "Main monitor"), (ACTIVE, "Monitor I'm playing on"), ("1", "One"), ("2", "Two")]));
        assert_eq!(current, "");
        d.open = vec![("cs2".into(), "Counter-Strike 2".into()), ("mc".into(), "Minecraft 1.21".into())];
        d.choose(Monitor, "game:mc/Minecraft 1.20");
        assert_eq!(config::chosen(&d.config.monitor), Some(("mc", "Minecraft 1.20")));
        assert_eq!(d.choices(Monitor).0.iter().map(|c| c.1.as_str()).collect::<Vec<_>>(), ["Game detected", "Minecraft 1.20", "Counter-Strike 2"]);
        d.choose(Source, "Window");
        assert_eq!((d.label(Source), d.label(Monitor)), ("Window".into(), "Minecraft 1.20".into()), "the same choice again changes nothing");
        d.choose(Source, "Display");
        assert_eq!(d.label(Monitor), "Main monitor");
        d.choose(Monitor, "1");
        assert_eq!((d.label(Monitor), d.label(MicDevice)), ("One".into(), "Windows default".into()));
        assert_eq!(d.choices(MicDevice).0.len(), 1);
        d.outputs = vec![("3".into(), "Headset".into())];
        d.choose(PcDevice, "3");
        assert_eq!((d.label(PcDevice), d.config.mic_device.as_str()), ("Headset".into(), ""));
        assert_eq!(d.choices(Rate).1, "60");
        d.choose(Rate, "50");
        assert_eq!((d.config.fps, d.label(Rate)), (Some(50), "50 FPS".into()));
        d.choose(Rate, "auto");
        assert_eq!((d.config.fps, d.label(Rate)), (None, "Match Hz".into()));
    }

    #[test]
    fn microphone_volume_needs_the_microphone_on() {
        let mut d = draft();
        d.slide(MicVolume, 9999, (0, 100));
        assert_eq!(d.label(MicVolume), "100%");
        d.step(Mic, true);
        d.slide(MicVolume, 9999, (0, 100));
        d.step(MicVolume, true);
        assert_eq!(d.label(MicVolume), "300%");
        d.slide(MicVolume, 0, (0, 100));
        assert_eq!(d.label(MicVolume), "0%");
        d.slide(OwnVolume, 52, (0, 100));
        assert_eq!(d.label(OwnVolume), "50%");
        d.slide(OwnVolume, 0, (0, 100));
        assert_eq!(d.label(OwnVolume), "Off");
    }

    #[test]
    fn controls_do_not_overlap() {
        for banner in [false, true] {
            for (width, height) in [MIN, (WIDTH, HEIGHT), (751, 684), (1100, 900), (2560, 1400)] {
                let at = Layout { width, height, banner, ..NORMAL };
                let mut items: Vec<_> = ITEMS.iter().map(|(i, p, _)| (*i, *p, at.area(*i))).collect();
                // The icons are on top of their own card, so the cards are checked apart.
                items.extend((0..6).flat_map(|n| [Trim(n), ForDiscord(n), Delete(n), DeleteCopy(n)]).map(|i| (i, ALL + 1, at.area(i))));
                items.extend((0..6).map(|n| (Play(n), ALL + 2, at.area(Play(n)))));
                for (n, (a, page, [l, t, r, b])) in items.iter().enumerate() {
                    assert!(*l >= 0 && *t >= 0 && l < r && t < b && *r <= width && (*page > ALL || *b <= height), "{a:?}");
                    for (c, page2, [l2, t2, r2, b2]) in &items[n + 1..] {
                        let apart = page != page2 && (*page != ALL && *page2 != ALL || *page2 > ALL);
                        assert!(apart || r <= l2 || r2 <= l || b <= t2 || b2 <= t, "{a:?} overlaps {c:?} at {width}x{height}");
                    }
                }
                for (i, page, [l, t, r, b]) in items.iter().filter(|i| i.1 < ALL && !matches!(i.0, Folder | Games | ClipSearch | ClipSort)) {
                    let inside = PAGES[*page].1.iter().any(|(_, rows)| rows.windows(2).any(|w| w[0] < *t && *b < w[1]));
                    assert!(inside && *l >= LEFT + INSET && *r <= at.right() - INSET, "{i:?} is not in a row");
                }
                // The ends of a clip stay apart, also when they are at the same place, and no editor controls overlap.
                let trimming = Layout { cut: (0.5, 0.5), ..at };
                let areas = [TrimStart, TrimStop, TrimBack, TrimSave].map(|i| trimming.area(i));
                assert!(areas[0][2] <= areas[1][0] && areas[2][2] <= areas[3][0] && areas[1][3] <= areas[2][1]);
                assert!(trimming.trim_box()[3] > 200 && areas[3][3] <= at.bottom());
                let editor = [
                    TrimPrev, TrimNext, TrimReveal, TrimPlay, TrimBack5, TrimToggle, TrimFwd5,
                    TrimGameMute, TrimGameVol, TrimMicMute, TrimMicVol, TrimRename, TrimReplace, TrimBack, TrimDiscord, TrimSave,
                ]
                .map(|i| (i, trimming.area(i)));
                for (n, (a, [l, t, r, b])) in editor.iter().enumerate() {
                    assert!(*l >= LEFT && *t >= 0 && l < r && t < b && *r <= width && *b <= at.bottom(), "{a:?} out of bounds at {width}x{height}");
                    for (c, [l2, t2, r2, b2]) in &editor[n + 1..] {
                        assert!(r <= l2 || r2 <= l || b <= t2 || b2 <= t, "{a:?} overlaps {c:?} at {width}x{height}");
                    }
                }
                // What can be done with chosen clips fits under them, and Select above them.
                let areas = [SelectAll, SelectStop, DeleteSelected].map(|i| at.area(i));
                assert!(areas[0][0] >= LEFT + 80 && areas[0][2] <= areas[1][0] && areas[1][2] <= areas[2][0] && areas[2][3] <= height && areas[0][1] >= at.bottom());
                assert!(at.area(Select)[1] >= HEADER_HEIGHT - 4 && at.area(Select)[3] <= at.card(0)[1]);
                // On the page with screenshots the list of games starts after the longer name.
                let (games, folder) = (Layout { shots: true, ..at }.area(Games), at.area(Folder));
                assert!(games[0] >= LEFT + 105 && games[0] + 40 < games[2] && games[2] <= folder[0]);
                // The last clip can be scrolled into view.
                let end = Layout { scroll: at.max_scroll(50), ..at };
                assert!(end.card(49)[3] <= end.bottom());
            }
        }
    }
}
