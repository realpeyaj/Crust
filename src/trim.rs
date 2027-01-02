//! Cuts a clip shorter without encoding it again. The pictures for the settings come from a process that lives only
//! while a clip is being trimmed (`Crust.exe look`), because video drivers keep memory until their process ends. The new file
//! is made by another one (`Crust.exe trim`).

use crate::audio::{BLOCK, RATE};
use crate::buffer::SECOND;
use crate::toast::Look;
use crate::{game, mp4, sound, toast, video};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::os::windows::io::{AsHandle, AsRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::io::{BufRead, Read, Write};
use std::process::{ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::Win32::Foundation::{CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, FreeLibrary, HANDLE, HMODULE, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::DirectComposition::{IDCompositionDesktopDevice, IDCompositionRectangleClip, IDCompositionTarget, IDCompositionVisual2};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::{CreateBitmap, InvalidateRect};
use windows::Win32::Media::Audio::{
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
    IAudioClient, IAudioRenderClient, IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX, WAVE_FORMAT_PCM,
    eConsole, eRender,
};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{CLSCTX_ALL, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::System::Threading::{
    BELOW_NORMAL_PRIORITY_CLASS, GetCurrentProcess, PROCESS_MODE_BACKGROUND_BEGIN, PROCESS_MODE_BACKGROUND_END, SetPriorityClass,
};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::core::{BSTR, Error, GUID, HRESULT, HSTRING, Interface, Result, implement_decl, s, w};

/// Added to the name of the clip.
pub const MARK: &str = " trimmed";
/// Subfolder for trimmed clips when kept apart from raw ones.
pub const FOLDER: &str = "Trimmed";
/// The shortest clip that can be made.
pub const SHORTEST: i64 = SECOND;
/// Pictures are at least this wide, or as wide as they are shown in a bigger window.
const WIDE: u32 = 960;
/// Number of amplitude bars sent for the timeline audio waveform.
const WAVE_BINS: usize = 160;

/// A clip can only start at a keyframe, so that is where the start goes. The end can be anywhere.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum End {
    Start,
    Stop,
}

/// What the other process is asked for.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Ask {
    Look(End, i64),
    /// Show the frame at any playhead time without changing start or stop.
    Seek(i64),
    /// From one time to another, with sound.
    Play(i64, i64),
    /// How big the box for the playing video is, in pixels.
    Size(i32, i32),
    /// Live preview volumes in percent (0..=200 each; 0 mutes) for Game/Audio and Mic.
    Volume(u32, u32),
    Pause,
}

impl Ask {
    fn read(line: &str) -> Option<Self> {
        let mut words = line.split(' ');
        let what = words.next()?;
        let mut time = || words.next()?.parse::<i64>().ok();
        Some(match what {
            "start" => Ask::Look(End::Start, time()?),
            "stop" => Ask::Look(End::Stop, time()?),
            "seek" => Ask::Seek(time()?),
            "play" => Ask::Play(time()?, time()?),
            "size" => Ask::Size(time()? as i32, time()? as i32),
            "vol" => {
                let g = time()?.clamp(0, 200) as u32;
                let m = time().unwrap_or(100).clamp(0, 200) as u32;
                Ask::Volume(g, m)
            }
            "pause" => Ask::Pause,
            _ => return None,
        })
    }
}

/// What the settings show of the clip that is being trimmed. Times are in units of 100 ns.
#[derive(Default)]
pub struct View {
    /// 0 until the clip is open.
    pub length: i64,
    pub start: i64,
    pub stop: i64,
    /// Native video dimensions and frame rate, for the top info bar.
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// 1 for single audio track, 2 when separate Game and Microphone tracks or files exist.
    pub tracks: u32,
    /// Peak amplitude bars (0..=255) across the clip for Game/Audio and Microphone tracks.
    pub game_wave: Vec<u8>,
    pub mic_wave: Vec<u8>,
    pub picture: Option<crate::settings::Picture>,
    /// The user is dragging an end. The start goes to its keyframe after that, or it would jump under the mouse.
    pub held: bool,
    pub playing: bool,
    /// Current playhead time, while playing or after scrubbing on the timeline.
    pub at: Option<i64>,
    /// The video that plays covers the picture: its handle in the other process, and its size.
    pub video: Option<(i64, [i32; 2])>,
    /// Windows can show it, but not play it.
    pub unplayable: bool,
    /// It can't be opened.
    pub failed: bool,
    /// Windows has nothing to show its picture with, but it can be cut.
    pub blind: bool,
}

pub struct Trimmer {
    pub clip: PathBuf,
    pub view: Arc<Mutex<View>>,
    /// How big the clip is.
    pub bytes: u64,
    /// Audio track volume levels in percent (0..=200) and mute toggles for export.
    pub game_volume: u32,
    pub mic_volume: u32,
    pub game_muted: bool,
    pub mic_muted: bool,
    /// When true, Save replaces the original clip in place instead of writing a separate copy.
    pub replace: bool,
    /// The other process ends when this is gone.
    ask: Option<ChildStdin>,
    process: Option<OwnedHandle>,
    /// The size that the other process was told last.
    size: [i32; 2],
    screen: Option<Screen>,
}

struct Library(HMODULE);

impl Drop for Library {
    fn drop(&mut self) {
        let _ = unsafe { FreeLibrary(self.0) };
    }
}

/// Shows the video of the other process over the window. The graphics card draws it, without a detour through memory.
struct Screen {
    /// What it was made for.
    video: i64,
    device: IDCompositionDesktopDevice,
    visual: IDCompositionVisual2,
    clip: IDCompositionRectangleClip,
    target: IDCompositionTarget,
    /// Dropped last, after all DirectComposition COM objects are released.
    _library: Library,
}

impl Screen {
    unsafe fn new(window: HWND, process: &OwnedHandle, video: i64) -> Result<Self> {
        unsafe {
            let (mut own, me) = (HANDLE::default(), GetCurrentProcess());
            DuplicateHandle(HANDLE(process.as_raw_handle()), HANDLE(video as _), me, &mut own, 0, false, DUPLICATE_SAME_ACCESS)?;
            let make = || {
                // Loaded only now, or it would be in the memory of the recorder all the time.
                let library = Library(LoadLibraryExW(w!("dcomp.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)?);
                let create = GetProcAddress(library.0, s!("DCompositionCreateDevice2")).ok_or_else(Error::from_thread)?;
                let create: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT = std::mem::transmute(create);
                let mut device = std::ptr::null_mut();
                create(std::ptr::null_mut(), &IDCompositionDesktopDevice::IID, &mut device).ok()?;
                let device = IDCompositionDesktopDevice::from_raw(device);
                let target = device.CreateTargetForHwnd(window, true)?;
                let (visual, clip) = (device.CreateVisual()?, device.CreateRectangleClip()?);
                visual.SetContent(&device.CreateSurfaceFromHandle(own)?)?;
                visual.SetClip(&clip)?;
                target.SetRoot(&visual)?;
                Ok(Screen { video, device, visual, clip, target, _library: library })
            };
            let made = make();
            let _ = CloseHandle(own);
            made
        }
    }

    unsafe fn place(&self, [l, t, r, b]: [i32; 4], [width, height]: [i32; 2], radius: i32) -> Result<()> {
        unsafe {
            self.visual.SetOffsetX2(((l + r - width) / 2) as f32)?;
            self.visual.SetOffsetY2(((t + b - height) / 2) as f32)?;
            self.clip.SetLeft2(0.0)?;
            self.clip.SetTop2(0.0)?;
            self.clip.SetRight2(width as f32)?;
            self.clip.SetBottom2(height as f32)?;
            let radius = radius as f32;
            self.clip.SetTopLeftRadiusX2(radius)?;
            self.clip.SetTopLeftRadiusY2(radius)?;
            self.clip.SetTopRightRadiusX2(radius)?;
            self.clip.SetTopRightRadiusY2(radius)?;
            self.clip.SetBottomLeftRadiusX2(radius)?;
            self.clip.SetBottomLeftRadiusY2(radius)?;
            self.clip.SetBottomRightRadiusX2(radius)?;
            self.clip.SetBottomRightRadiusY2(radius)?;
            self.device.Commit()
        }
    }
}

/// What the other process sends, before the pixels of a picture: what it is, two values, and the size of the picture.
type Message = [i64; 5];
/// The clip is open: its length, and whether there are no pictures.
const OPENED: i64 = 0;
/// The picture for a start: the time that was asked for, and the one it is at.
const STARTS: i64 = 1;
/// Another picture.
const SHOWS: i64 = 2;
/// It plays: the time, the size of the video (the width in the upper half), and its handle where the width of a picture
/// would be. Without a height there are no pixels.
const PLAYS: i64 = 3;
/// It played to the end, or it can't be played.
const PLAYED: i64 = 4;
/// Clip metadata: `a` = (width << 32) | height, `b` = fps, `width` = audio track count.
const INFO: i64 = 5;
/// Audio waveform bars: `a` = track (0 = game/main, 1 = mic), `b` = byte count of peak bars following the header.
const WAVE: i64 = 6;

impl Drop for Screen {
    fn drop(&mut self) {
        // Or the last picture stays on the window.
        unsafe {
            let _ = self.target.SetRoot(None);
            let _ = self.device.Commit();
        }
    }
}

impl Trimmer {
    /// `size` is that of the box for the picture, in pixels.
    pub fn new(clip: PathBuf, window: HWND, size: [i32; 2]) -> Self {
        let view = Arc::new(Mutex::new(View::default()));
        let start = || Command::new(crate::own_path()?).arg("look").arg(&clip).arg(size[0].to_string()).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn();
        let mut process = None;
        let ask = match start() {
            Ok(mut looker) => {
                process = looker.as_handle().try_clone_to_owned().ok();
                let ask = looker.stdin.take();
                let (shown, window, from) = (view.clone(), window.0 as usize, looker.stdout.take().unwrap());
                std::thread::spawn(move || {
                    let window = || Some(HWND(window as _));
                    receive(from, &shown, |plays| {
                        let _ = unsafe {
                            if plays { PostMessageW(window(), crate::settings::WM_PLAYS, WPARAM(0), LPARAM(0)) } else { InvalidateRect(window(), None, false).ok() }
                        };
                    });
                    // Lets Windows forget it.
                    let _ = looker.wait();
                });
                ask
            }
            Err(e) => {
                crate::log(&format!("Trim: {e}"));
                view.lock().unwrap().failed = true;
                None
            }
        };
        let bytes = std::fs::metadata(&clip).map_or(0, |m| m.len());
        Trimmer {
            clip,
            view,
            bytes,
            game_volume: 100,
            mic_volume: 100,
            game_muted: false,
            mic_muted: false,
            replace: false,
            ask,
            process,
            size: [0; 2],
            screen: None,
        }
    }

    /// Moves the playhead to `time` without changing the trim start or stop handles.
    pub fn seek(&mut self, time: i64) {
        let time = {
            let mut view = self.view.lock().unwrap();
            if view.length <= 0 {
                return;
            }
            let time = time.clamp(0, view.length);
            view.playing = false;
            view.at = Some(time);
            time
        };
        self.ask(&format!("seek {time}"));
    }

    /// Jumps the playhead forward or backward by `delta` (in 100 ns units).
    pub fn jump(&mut self, delta: i64) {
        let target = {
            let view = self.view.lock().unwrap();
            if view.length <= 0 {
                return;
            }
            let base = view.at.unwrap_or(view.start);
            (base + delta).clamp(view.start, view.stop)
        };
        self.seek(target);
    }

    pub fn effective_game_volume(&self) -> u32 {
        if self.game_muted { 0 } else { self.game_volume }
    }

    pub fn effective_mic_volume(&self) -> u32 {
        if self.mic_muted { 0 } else { self.mic_volume }
    }

    /// Sends the current effective preview volumes (0..=200%) for Game/Audio and Mic to the live player.
    pub fn sync_preview_volume(&mut self) {
        let (g, m) = (self.effective_game_volume(), self.effective_mic_volume());
        self.ask(&format!("vol {g} {m}"));
    }

    /// Whether anything has been trimmed, remixed, or muted.
    pub fn has_changes(&self) -> bool {
        let v = self.view.lock().unwrap();
        if v.length <= 0 {
            return false;
        }
        v.start > 0
            || v.stop < v.length
            || self.effective_game_volume() != 100
            || (v.tracks >= 2 && self.effective_mic_volume() != 100)
    }

    /// Builds arguments for `Crust.exe trim ...`.
    pub fn export_args(&self) -> Option<Vec<String>> {
        if !self.has_changes() {
            return None;
        }
        let v = self.view.lock().unwrap();
        Some(vec![
            "trim".into(),
            v.start.to_string(),
            v.stop.to_string(),
            self.clip.display().to_string(),
            self.effective_game_volume().to_string(),
            self.effective_mic_volume().to_string(),
            if self.replace { "replace" } else { "copy" }.into(),
        ])
    }

    /// Builds arguments for `Crust.exe small ...`, carrying any current trim or volume edits.
    pub fn discord_args(&self) -> Vec<String> {
        let mut args = vec!["small".into(), self.clip.display().to_string()];
        if self.has_changes() {
            let v = self.view.lock().unwrap();
            args.extend([
                v.start.to_string(),
                v.stop.to_string(),
                self.effective_game_volume().to_string(),
                self.effective_mic_volume().to_string(),
            ]);
        }
        args
    }

    /// Renames the clip (along with any Discord copy or separate audio files) in place.
    pub fn rename(&mut self, new_stem: &str) -> std::result::Result<PathBuf, String> {
        let clean: String = new_stem.trim().chars().filter(|c| !matches!(*c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') && !c.is_control()).collect();
        let clean = clean.trim_end_matches(['.', ' ']);
        if clean.is_empty() {
            return Err("Enter a file name first.".into());
        }
        let target = self.clip.with_file_name(format!("{clean}.mp4"));
        if target == self.clip {
            return Ok(target);
        }
        if target.exists() {
            return Err("A clip with that name already exists.".into());
        }
        // Release preview handles before renaming on Windows; retry briefly while the helper process exits.
        self.ask = None;
        self.screen = None;
        let mut renamed = Err(std::io::Error::other(""));
        for _ in 0..10 {
            renamed = std::fs::rename(&self.clip, &target);
            if renamed.is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        renamed.map_err(|_| "Could not rename the clip. Close it in other apps first.".to_string())?;
        let old_copy = crate::small::copy_name(&self.clip);
        if old_copy.exists() {
            let _ = std::fs::rename(&old_copy, crate::small::copy_name(&target));
        }
        for (old, new) in mp4::part_names(&self.clip).into_iter().zip(mp4::part_names(&target)) {
            if old.exists() {
                let _ = std::fs::rename(&old, &new);
            }
        }
        self.clip = target.clone();
        Ok(target)
    }

    /// The mouse let go of an end.
    pub fn let_go(&mut self) {
        let start = {
            let mut view = self.view.lock().unwrap();
            view.held = false;
            view.start
        };
        if start > 0 {
            self.go(End::Start, start);
        }
    }

    /// Moves one end, as far as the other one allows, and shows the picture there.
    pub fn go(&mut self, end: End, time: i64) {
        let mut view = self.view.lock().unwrap();
        if view.length <= SHORTEST {
            return;
        }
        let time = match end {
            End::Start => time.clamp(0, view.stop - SHORTEST),
            End::Stop => time.clamp(view.start + SHORTEST, view.length),
        };
        *match end {
            End::Start => &mut view.start,
            End::Stop => &mut view.stop,
        } = time;
        (view.playing, view.at) = (false, None);
        drop(view);
        self.ask(&format!("{} {time}", if end == End::Start { "start" } else { "stop" }));
    }

    /// Puts the video over `area` of the window while it plays, and takes it away after that.
    pub fn cover(&mut self, window: HWND, area @ [l, t, r, b]: [i32; 4], radius: i32) {
        let (video, playing) = {
            let view = self.view.lock().unwrap();
            (view.video, view.playing)
        };
        if playing && self.size != [r - l, b - t] {
            self.size = [r - l, b - t];
            self.ask(&format!("size {} {}", r - l, b - t));
        }
        let Some((handle, size)) = video else {
            self.screen = None;
            return;
        };
        let shown = || unsafe {
            if self.screen.as_ref().is_none_or(|s| s.video != handle) {
                // A window can have only one.
                self.screen = None;
                let process = self.process.as_ref().ok_or(MF_E_INVALIDMEDIATYPE)?;
                self.screen = Some(Screen::new(window, process, handle)?);
            }
            self.screen.as_ref().unwrap().place(area, size, radius)
        };
        if let Err(e) = { shown }() {
            crate::log(&format!("Trim: can't show the video: {} ({:#010x})", e.message(), e.code().0));
            let mut view = self.view.lock().unwrap();
            (view.playing, view.at, view.video, view.unplayable) = (false, None, None, true);
            drop(view);
            self.ask("pause");
        }
    }

    /// Plays what will be kept, or pauses it.
    pub fn play(&mut self) {
        let mut view = self.view.lock().unwrap();
        if view.length == 0 || view.blind || view.unplayable {
            return;
        }
        view.playing = !view.playing;
        let from = view.at.filter(|at| (view.start..view.stop).contains(at)).unwrap_or(view.start);
        let wanted = if view.playing { format!("play {from} {}", view.stop) } else { "pause".into() };
        drop(view);
        // The size goes along with the next drawing.
        self.size = [0; 2];
        self.ask(&wanted);
    }

    fn ask(&mut self, what: &str) {
        if let Some(ask) = &mut self.ask {
            let _ = writeln!(ask, "{what}");
        }
    }
}

/// Takes what the other process sends until it ends. `redraw` gets whether only the next picture of playing is new.
fn receive(mut from: impl Read, view: &Mutex<View>, redraw: impl Fn(bool)) {
    let mut next = || -> std::io::Result<(Message, Vec<u8>)> {
        let mut message = [0; 5];
        for value in &mut message {
            let mut bytes = [0; 8];
            from.read_exact(&mut bytes)?;
            *value = i64::from_le_bytes(bytes);
        }
        let payload = if message[0] == WAVE { message[2].clamp(0, 4096) as usize } else { (message[3] * message[4] * 4) as usize };
        let mut pixels = vec![0; payload];
        from.read_exact(&mut pixels)?;
        Ok((message, pixels))
    };
    while let Ok(([what, a, b, width, height], pixels)) = next() {
        let made = (what != WAVE && !pixels.is_empty()).then(|| unsafe { CreateBitmap(width as i32, height as i32, 1, 32, Some(pixels.as_ptr() as _)) });
        let mut view = view.lock().unwrap();
        match what {
            OPENED => (view.length, view.stop, view.blind) = (a, a, b != 0),
            INFO => {
                view.width = (a >> 32) as u32;
                view.height = a as u32;
                view.fps = b as u32;
                view.tracks = width as u32;
            }
            WAVE => {
                if a == 0 {
                    view.game_wave = pixels;
                } else {
                    view.mic_wave = pixels;
                }
            }
            // Unless it was moved again meanwhile.
            STARTS if view.start == a && !view.held => view.start = b,
            PLAYS if view.playing => (view.at, view.video) = (Some(a), Some((width, [(b >> 32) as i32, b as i32]))),
            PLAYED => (view.playing, view.at, view.unplayable) = (false, None, b != 0),
            _ => {}
        }
        if let Some(made) = made.filter(|m| !m.is_invalid()) {
            view.picture = Some(crate::settings::Picture(made));
            if !view.playing {
                // The video stays until there is a picture of where it stopped.
                view.video = None;
            }
        }
        drop(view);
        redraw(what == PLAYS);
    }
    let mut view = view.lock().unwrap();
    if view.length == 0 {
        view.failed = true;
        drop(view);
        redraw(false);
    }
}

/// The other process: sends the pictures that are asked for.
pub fn look(clip: &Path, width: u32) {
    let (ask, asked) = channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(std::result::Result::ok) {
            if let Some(wanted) = Ask::read(&line) {
                let _ = ask.send(wanted);
            }
        }
        // Nobody looks anymore.
        std::process::exit(0);
    });
    let watching = unsafe {
        let _ = SetPriorityClass(GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS);
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        MFStartup(MF_VERSION, MFSTARTUP_FULL).and_then(|_| watch(clip, width.max(WIDE), &asked))
    };
    if let Err(e) = watching {
        crate::log(&format!("Trim: {}", e.message()));
    }
}

static OUT: Mutex<()> = Mutex::new(());

fn send(message: Message, pixels: &[u8]) -> Result<()> {
    let _guard = OUT.lock().unwrap();
    let mut out = std::io::stdout().lock();
    let head: Vec<u8> = message.iter().flat_map(|v| v.to_le_bytes()).collect();
    Ok(out.write_all(&head).and_then(|_| out.write_all(pixels)).and_then(|_| out.flush())?)
}

/// The clip as pictures that fit the settings, or as it is in the file when Windows can't decode it.
struct Pictures {
    reader: IMFSourceReader,
    size: Option<(u32, u32)>,
    native_size: (u32, u32),
    fps: u32,
    length: i64,
    frame: i64,
    device: Option<IDXGIDevice>,
}

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

unsafe fn open(clip: &Path, chip: bool, widest: u32) -> Result<Pictures> {
    unsafe {
        let mut attributes = None;
        MFCreateAttributes(&mut attributes, 4)?;
        let attributes = attributes.unwrap();
        attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
        // Or the decoder holds back every picture until it has several more: 100 ms instead of 15 for each.
        attributes.SetUINT32(&MF_LOW_LATENCY, 1)?;
        let mut device = None;
        if chip {
            let made = video::create_device(None)?.0;
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.unwrap();
            manager.ResetDevice(&made, token)?;
            attributes.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
            attributes.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, &manager)?;
            device = Some(made.cast()?);
        }
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(clip), &attributes)?;
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        reader.SetStreamSelection(VIDEO, true)?;
        let native = reader.GetNativeMediaType(VIDEO, 0)?;
        let (size, rate) = (native.GetUINT64(&MF_MT_FRAME_SIZE)?, native.GetUINT64(&MF_MT_FRAME_RATE)?);
        let (width, height) = ((size >> 32) as u32, size as u32);
        // Never made bigger. Video needs even sizes.
        let to = width.min(widest);
        let (to, high) = (to & !1, (height as u64 * to as u64 / width.max(1) as u64) as u32 & !1);
        let rgb = MFCreateMediaType()?;
        rgb.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        rgb.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
        rgb.SetUINT64(&MF_MT_FRAME_SIZE, mp4::pack(to, high))?;
        rgb.SetUINT32(&MF_MT_DEFAULT_STRIDE, to * 4)?;
        let size = reader.SetCurrentMediaType(VIDEO, None, &rgb).is_ok().then_some((to, high));
        let length = reader.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)?;
        let length = length.Anonymous.Anonymous.Anonymous.uhVal as i64;
        let fps = ((rate >> 32) as f64 / (rate as u32).max(1) as f64).round() as u32;
        let frame = SECOND * (rate as u32).max(1) as i64 / (rate >> 32).max(1) as i64;
        Ok(Pictures { reader, size, native_size: (width, height), fps, length, frame, device })
    }
}

impl Pictures {
    fn seek(&self, time: i64) -> Result<()> {
        unsafe {
            if let Some(device) = &self.device {
                // A game that is being played goes first.
                let _ = device.SetGPUThreadPriority(if game::current().is_some() { -7 } else { 0 });
            }
            // Past the last picture there would be nothing.
            let time = time.min(self.length - 2 * self.frame).max(0);
            self.reader.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(time))
        }
    }

    /// The next picture and its time. None at the end.
    fn next(&self) -> Result<Option<(i64, IMFSample)>> {
        loop {
            let (mut flags, mut time, mut sample) = (0, 0, None);
            unsafe { self.reader.ReadSample(VIDEO, 0, None, Some(&mut flags), Some(&mut time), Some(&mut sample))? };
            if let Some(sample) = sample {
                return Ok(Some((time, sample)));
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return Ok(None);
            }
        }
    }

    /// Sends a picture, or only the message when there is none.
    fn show(&self, what: i64, a: i64, b: i64, sample: &IMFSample) -> Result<()> {
        let Some((width, height)) = self.size else { return send([what, a, b, 0, 0], &[]) };
        unsafe {
            let buffer = sample.ConvertToContiguousBuffer()?;
            let (mut data, mut bytes) = (std::ptr::null_mut(), 0);
            buffer.Lock(&mut data, None, Some(&mut bytes))?;
            let need = width as usize * height as usize * 4;
            let sent = if bytes as usize >= need {
                send([what, a, b, width as i64, height as i64], std::slice::from_raw_parts(data, need))
            } else {
                Err(MF_E_BUFFERTOOSMALL.into())
            };
            buffer.Unlock()?;
            sent
        }
    }
}

/// Tells when the player is ready, or that it can't play the clip.
struct Ready(std::sync::mpsc::Sender<bool>);

implement_decl! {
    impl Ready as Ready_Impl: [IMFMediaEngineNotify]
}

impl IMFMediaEngineNotify_Impl for Ready_Impl {
    fn EventNotify(&self, event: u32, _: usize, _: u32) -> Result<()> {
        match MF_MEDIA_ENGINE_EVENT(event as i32) {
            MF_MEDIA_ENGINE_EVENT_CANPLAY => drop(self.0.send(true)),
            MF_MEDIA_ENGINE_EVENT_ERROR => drop(self.0.send(false)),
            _ => {}
        }
        Ok(())
    }
}

/// Windows' own player, which keeps the picture and the sound together and draws by itself.
struct Player {
    engine: IMFMediaEngineEx,
    /// Its video, for the other process. Every question for it makes another handle, and there is none until it plays.
    video: std::cell::OnceCell<HANDLE>,
}

impl Player {
    unsafe fn new(clip: &Path) -> Result<Self> {
        unsafe {
            let device = video::create_device(None)?.0;
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.unwrap();
            manager.ResetDevice(&device, token)?;
            if game::current().is_some() {
                // The game goes first.
                let _ = device.cast::<IDXGIDevice>()?.SetGPUThreadPriority(-7);
            }
            let (ready, wait) = channel();
            let notify: IMFMediaEngineNotify = Ready(ready).into();
            let mut attributes = None;
            MFCreateAttributes(&mut attributes, 3)?;
            let attributes = attributes.unwrap();
            attributes.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &notify)?;
            attributes.SetUnknown(&MF_MEDIA_ENGINE_DXGI_MANAGER, &manager)?;
            attributes.SetUINT32(&MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32)?;
            let factory: IMFMediaEngineClassFactory = CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)?;
            let engine: IMFMediaEngineEx = factory.CreateInstance(0, &attributes)?.cast()?;
            engine.SetSource(&BSTR::from(clip.to_string_lossy().as_ref()))?;
            if !wait.recv_timeout(Duration::from_secs(10)).unwrap_or(false) {
                let _ = engine.Shutdown();
                return Err(MF_E_INVALIDMEDIATYPE.into());
            }
            engine.EnableWindowlessSwapchainMode(true)?;
            Ok(Player { engine, video: Default::default() })
        }
    }

    fn video(&self) -> Option<HANDLE> {
        if self.video.get().is_none() {
            let video = unsafe { self.engine.GetVideoSwapchainHandle() }.ok().filter(|v| !v.is_invalid())?;
            let _ = self.video.set(video);
        }
        self.video.get().copied()
    }

    /// Makes the video as big as fits in a box. Returns its size.
    unsafe fn fit(&self, (width, height): (i32, i32)) -> Result<(i32, i32)> {
        unsafe {
            let (mut wide, mut high) = (0, 0);
            self.engine.GetNativeVideoSize(Some(&mut wide), Some(&mut high))?;
            let size = fit((wide, high), (width, height));
            self.engine.UpdateVideoStream(None, Some(&RECT { left: 0, top: 0, right: size.0, bottom: size.1 }), None)?;
            Ok(size)
        }
    }
}

/// Lightweight WASAPI live audio mixer for clip preview: supports 0..=200% boost and independent Game + Mic tracks.
struct PreviewAudio {
    stop: Arc<AtomicBool>,
    ready: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl PreviewAudio {
    fn start(clip: &Path, streams: &[u32], from: i64, to: i64, volumes: Arc<[AtomicU32; 2]>) -> Option<Self> {
        let parts = mp4::part_names(clip);
        let (game_src, mic_src) = if streams.len() >= 3 {
            ((clip.to_path_buf(), streams[1]), Some((clip.to_path_buf(), streams[0])))
        } else if parts[0].exists() && parts[1].exists() {
            let first = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
            ((parts[0].clone(), first), Some((parts[1].clone(), first)))
        } else if let Some(&s) = streams.last() {
            ((clip.to_path_buf(), s), None)
        } else {
            return None;
        };
        let stop = Arc::new(AtomicBool::new(false));
        let ready = Arc::new(AtomicBool::new(false));
        let (tx, rx) = channel();
        let (s_flag, r_flag) = (stop.clone(), ready.clone());
        let thread = std::thread::spawn(move || {
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            let setup = unsafe { Self::open(&game_src, mic_src.as_ref(), from) };
            let Ok((client, render, buf_frames, game, mic)) = setup else {
                let _ = tx.send(false);
                return;
            };
            let _ = tx.send(true);
            while !r_flag.load(Ordering::Acquire) {
                if s_flag.load(Ordering::Relaxed) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            if unsafe { client.Start() }.is_err() {
                return;
            }
            let total_frames = ((to - from).max(0) * RATE / SECOND) as u64;
            let mut written_frames = 0u64;
            let mut g_buf = VecDeque::new();
            let mut m_buf = VecDeque::new();
            let (mut g_done, mut m_done) = (false, mic.is_none());
            while !s_flag.load(Ordering::Relaxed) && written_frames < total_frames {
                let Ok(padding) = (unsafe { client.GetCurrentPadding() }) else { break };
                let avail = buf_frames.saturating_sub(padding) as u64;
                let want_frames = avail.min(total_frames - written_frames) as usize;
                if want_frames == 0 {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                }
                let want_bytes = want_frames * BLOCK as usize;
                Self::fill(&game, game_src.1, from, &mut g_buf, &mut g_done, want_bytes);
                if let (Some(mr), Some((_, ms))) = (&mic, &mic_src) {
                    Self::fill(mr, *ms, from, &mut m_buf, &mut m_done, want_bytes);
                }
                if g_buf.is_empty() && m_buf.is_empty() && g_done && m_done {
                    break;
                }
                let g_chunk = Self::take(&mut g_buf, want_bytes);
                let m_chunk = Self::take(&mut m_buf, want_bytes);
                let gv = volumes[0].load(Ordering::Relaxed);
                let mv = volumes[1].load(Ordering::Relaxed);
                let mut mixed = mix_pcm(&g_chunk, &m_chunk, gv, mv);
                mixed.resize(want_bytes, 0);
                unsafe {
                    if let Ok(ptr) = render.GetBuffer(want_frames as u32) {
                        std::ptr::copy_nonoverlapping(mixed.as_ptr(), ptr, want_bytes);
                        let _ = render.ReleaseBuffer(want_frames as u32, 0);
                    }
                }
                written_frames += want_frames as u64;
            }
            let _ = unsafe { client.Stop() };
            drop(mic);
            drop(game);
        });
        if rx.recv_timeout(Duration::from_secs(2)).unwrap_or(false) {
            Some(PreviewAudio { stop, ready, thread: Some(thread) })
        } else {
            stop.store(true, Ordering::Relaxed);
            let _ = thread.join();
            None
        }
    }

    unsafe fn open(
        game_src: &(PathBuf, u32),
        mic_src: Option<&(PathBuf, u32)>,
        from: i64,
    ) -> Result<(IAudioClient, IAudioRenderClient, u32, IMFSourceReader, Option<IMFSourceReader>)> {
        unsafe {
            let enumr: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let device = enumr.GetDefaultAudioEndpoint(eRender, eConsole)?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let fmt = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_PCM as u16,
                nChannels: 2,
                nSamplesPerSec: RATE as u32,
                nAvgBytesPerSec: (RATE * BLOCK) as u32,
                nBlockAlign: BLOCK as u16,
                wBitsPerSample: 16,
                cbSize: 0,
            };
            let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 600_000, 0, &fmt, None)?;
            let buf_frames = client.GetBufferSize()?;
            let render: IAudioRenderClient = client.GetService()?;
            let game = open_pcm_reader(&game_src.0, game_src.1)?;
            let _ = game.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(from.max(0)));
            let mic = match mic_src {
                Some((p, s)) => {
                    let r = open_pcm_reader(p, *s)?;
                    let _ = r.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(from.max(0)));
                    Some(r)
                }
                None => None,
            };
            Ok((client, render, buf_frames, game, mic))
        }
    }

    fn fill(reader: &IMFSourceReader, stream: u32, from: i64, queue: &mut VecDeque<u8>, done: &mut bool, need: usize) {
        while queue.len() < need && !*done {
            let (mut flags, mut time, mut sample) = (0, 0, None);
            if unsafe { reader.ReadSample(stream, 0, None, Some(&mut flags), Some(&mut time), Some(&mut sample)) }.is_err() {
                *done = true;
                break;
            }
            if let Some(sample) = sample {
                if let Ok(buffer) = unsafe { sample.ConvertToContiguousBuffer() } {
                    let (mut ptr, mut len) = (std::ptr::null_mut(), 0);
                    if unsafe { buffer.Lock(&mut ptr, None, Some(&mut len)) }.is_ok() {
                        let slice = unsafe { std::slice::from_raw_parts(ptr, len as usize) };
                        let skip = if time < from { ((from - time) * RATE / SECOND) as usize * BLOCK as usize } else { 0 };
                        if skip < slice.len() {
                            queue.extend(&slice[skip..]);
                        }
                        let _ = unsafe { buffer.Unlock() };
                    }
                }
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                *done = true;
            }
        }
    }

    fn take(queue: &mut VecDeque<u8>, n: usize) -> Vec<u8> {
        let count = n.min(queue.len());
        queue.drain(..count).collect()
    }
}

impl Drop for PreviewAudio {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

    /// Plays a part. Returns where it stopped, and what was asked for, unless it came to the end.
impl Player {
    unsafe fn play(
        &self,
        clip: &Path,
        streams: &[u32],
        from: i64,
        to: i64,
        room: Option<(i32, i32)>,
        volumes: &Arc<[AtomicU32; 2]>,
        asked: &Receiver<Ask>,
    ) -> Result<(i64, Option<Ask>)> {
        unsafe {
            let audio = PreviewAudio::start(clip, streams, from, to, volumes.clone());
            if audio.is_some() {
                let _ = self.engine.SetMuted(true);
            } else {
                let g = volumes[0].load(Ordering::Relaxed);
                let _ = self.engine.SetMuted(g == 0);
                let _ = self.engine.SetVolume((g as f64 / 100.0).clamp(0.0, 1.0));
            }
            self.engine.SetCurrentTime(from as f64 / SECOND as f64)?;
            self.engine.Play()?;
            let (mut size, mut told) = (room.map(|room| self.fit(room)).transpose()?, std::time::Instant::now());
            let mut audio_started = false;
            loop {
                let wanted = asked.recv_timeout(Duration::from_millis(10));
                let at = ((self.engine.GetCurrentTime() * SECOND as f64) as i64).min(to);
                match wanted {
                    Err(RecvTimeoutError::Timeout) => {}
                    Ok(Ask::Size(width, height)) => size = Some(self.fit((width, height))?),
                    Ok(Ask::Volume(g, m)) => {
                        volumes[0].store(g.min(200), Ordering::Relaxed);
                        volumes[1].store(m.min(200), Ordering::Relaxed);
                        if audio.is_none() {
                            let _ = self.engine.SetMuted(g == 0);
                            let _ = self.engine.SetVolume((g as f64 / 100.0).clamp(0.0, 1.0));
                        }
                    }
                    wanted => {
                        self.engine.Pause()?;
                        return Ok((at, Some(wanted.unwrap_or(Ask::Pause))));
                    }
                }
                if let Ok(error) = self.engine.GetError() {
                    drop(error);
                    return Err(MF_E_INVALIDMEDIATYPE.into());
                }
                if self.engine.IsSeeking().as_bool() {
                    continue;
                }
                if !audio_started {
                    audio_started = true;
                    if let Some(a) = &audio {
                        a.ready.store(true, Ordering::Release);
                    }
                }
                if at >= to || self.engine.IsEnded().as_bool() {
                    self.engine.Pause()?;
                    return Ok((to, None));
                }
                // Not before the first new picture is there.
                if let Some((width, height)) = size
                    && at > from
                    && told.elapsed() >= Duration::from_millis(30)
                    && let Some(video) = self.video()
                {
                    told = std::time::Instant::now();
                    send([PLAYS, at, (width as i64) << 32 | height as i64, video.0 as i64, 0], &[])?;
                }
            }
        }
    }
}

/// The biggest size in a box with the same shape.
fn fit((width, height): (u32, u32), (most, high): (i32, i32)) -> (i32, i32) {
    let (width, height) = (width.max(1) as f64, height.max(1) as f64);
    let scale = (most as f64 / width).min(high as f64 / height);
    ((width * scale).round() as i32, (height * scale).round() as i32)
}

/// Counts audio streams in an MP4 file and returns their stream indices (Media Foundation lists them in reverse order).
unsafe fn audio_streams(reader: &IMFSourceReader) -> Vec<u32> {
    let mut found = Vec::new();
    for stream in 0.. {
        let Ok(kind) = (unsafe { reader.GetNativeMediaType(stream, 0) }) else { break };
        if unsafe { kind.GetGUID(&MF_MT_MAJOR_TYPE) }.is_ok_and(|g| g == MFMediaType_Audio) {
            found.push(stream);
        }
    }
    found
}

/// Opens a source reader configured to output 48 kHz 16-bit stereo PCM for one audio stream.
unsafe fn open_pcm_reader(path: &Path, stream: u32) -> Result<IMFSourceReader> {
    unsafe {
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path), None)?;
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        reader.SetStreamSelection(stream, true)?;
        let pcm = MFCreateMediaType()?;
        pcm.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        pcm.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
        pcm.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
        pcm.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE as u32)?;
        pcm.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        reader.SetCurrentMediaType(stream, None, &pcm)?;
        Ok(reader)
    }
}

/// Decodes one audio stream (or separate file) into `WAVE_BINS` peak bars (`0..=255`).
unsafe fn scan_wave(path: &Path, stream: u32, length: i64) -> Result<Vec<u8>> {
    unsafe {
        let reader = open_pcm_reader(path, stream)?;
        let mut peaks = vec![0u16; WAVE_BINS];
        let total = length.max(1);
        loop {
            let (mut flags, mut time, mut sample) = (0, 0, None);
            reader.ReadSample(stream, 0, None, Some(&mut flags), Some(&mut time), Some(&mut sample))?;
            if let Some(sample) = sample {
                let dur = sample.GetSampleDuration().unwrap_or(0).max(0);
                let buffer = sample.ConvertToContiguousBuffer()?;
                let (mut ptr, mut len) = (std::ptr::null_mut(), 0);
                buffer.Lock(&mut ptr, None, Some(&mut len))?;
                let samples = std::slice::from_raw_parts(ptr as *const i16, len as usize / 2);
                accumulate_peaks(&mut peaks, samples, time, dur, total);
                let _ = buffer.Unlock();
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                break;
            }
        }
        Ok(peaks.into_iter().map(compress_peak).collect())
    }
}

/// Folds decoded 16-bit PCM samples into peak buckets across `total` duration.
fn accumulate_peaks(peaks: &mut [u16], samples: &[i16], time: i64, dur: i64, total: i64) {
    if peaks.is_empty() || samples.is_empty() || total <= 0 {
        return;
    }
    let bins = peaks.len();
    let start_bin = ((time.max(0) as i128 * bins as i128) / total as i128).clamp(0, (bins - 1) as i128) as usize;
    let end_bin = (((time + dur).max(0) as i128 * bins as i128) / total as i128).clamp(start_bin as i128, (bins - 1) as i128) as usize;
    let span = end_bin - start_bin + 1;
    let chunk = (samples.len() / span).max(1);
    for (i, part) in samples.chunks(chunk).enumerate() {
        let bin = (start_bin + i).min(bins - 1);
        let peak = part.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
        if peak > peaks[bin] {
            peaks[bin] = peak;
        }
    }
}

/// Square-root amplitude curve so quiet speech is still visible alongside loud game peaks.
fn compress_peak(peak: u16) -> u8 {
    let norm = (peak as f32 / 32768.0).clamp(0.0, 1.0);
    (norm.sqrt() * 255.0).round() as u8
}

/// Opens the clip and shows what is asked for. Only the newest question counts.
unsafe fn watch(clip: &Path, widest: u32, asked: &Receiver<Ask>) -> Result<()> {
    let mut pictures = unsafe { open(clip, true, widest).ok().filter(|p| p.size.is_some()).map_or_else(|| open(clip, false, widest), Ok)? };
    let streams = unsafe { audio_streams(&pictures.reader) };
    let parts = mp4::part_names(clip);
    let has_parts = parts[0].exists() && parts[1].exists();
    let tracks = if streams.len() >= 3 || has_parts { 2 } else { 1 };
    send([OPENED, pictures.length, pictures.size.is_none() as i64, 0, 0], &[])?;
    let packed_size = ((pictures.native_size.0 as i64) << 32) | pictures.native_size.1 as i64;
    send([INFO, packed_size, pictures.fps as i64, tracks, 0], &[])?;
    // Scan audio waveforms on a background thread so the first preview frame appears right away.
    let (wave_clip, wave_len, wave_streams) = (clip.to_path_buf(), pictures.length, streams.clone());
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        if wave_streams.len() >= 3 {
            // Media Foundation lists Mp4Writer's [mixed, game, mic] in reverse: 0 = mic, 1 = game, 2 = mixed.
            if let Ok(game) = scan_wave(&wave_clip, wave_streams[1], wave_len) {
                let _ = send([WAVE, 0, game.len() as i64, 0, 0], &game);
            }
            if let Ok(mic) = scan_wave(&wave_clip, wave_streams[0], wave_len) {
                let _ = send([WAVE, 1, mic.len() as i64, 0, 0], &mic);
            }
        } else if has_parts {
            if let Ok(game) = scan_wave(&parts[0], MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32, wave_len) {
                let _ = send([WAVE, 0, game.len() as i64, 0, 0], &game);
            }
            if let Ok(mic) = scan_wave(&parts[1], MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32, wave_len) {
                let _ = send([WAVE, 1, mic.len() as i64, 0, 0], &mic);
            }
        } else if let Some(&s) = wave_streams.first()
            && let Ok(audio) = scan_wave(&wave_clip, s, wave_len)
        {
            let _ = send([WAVE, 0, audio.len() as i64, 0, 0], &audio);
        }
    });
    let mut chip = pictures.device.is_some();
    let mut question = Some(Ask::Look(End::Start, 0));
    let mut player = None;
    // Of the box for the video, and live preview volumes (0..=200% for Game and Mic).
    let mut room = None;
    let volumes = Arc::new([AtomicU32::new(100), AtomicU32::new(100)]);
    loop {
        let Some(wanted) = question.take().or_else(|| asked.recv().ok()) else { return Ok(()) };
        // More may have come while the last picture was made.
        let mut newest = None;
        for wanted in std::iter::once(wanted).chain(asked.try_iter()) {
            match wanted {
                Ask::Size(width, height) => room = Some((width, height)),
                Ask::Volume(g, m) => {
                    volumes[0].store(g.min(200), Ordering::Relaxed);
                    volumes[1].store(m.min(200), Ordering::Relaxed);
                }
                _ => newest = Some(wanted),
            }
        }
        let Some(wanted) = newest else { continue };
        let mut played = false;
        let (end, time) = match wanted {
            Ask::Look(end, time) => (end, time),
            Ask::Seek(time) => (End::Stop, time),
            Ask::Pause | Ask::Size(..) | Ask::Volume(..) => continue,
            Ask::Play(from, to) => {
                let done = unsafe {
                    player
                        .take()
                        .map_or_else(|| Player::new(clip), Ok)
                        .and_then(|p| p.play(clip, &streams, from, to, room, &volumes, asked).map(|done| (p, done)))
                };
                match done {
                    Ok((p, (at, next))) => {
                        player = Some(p);
                        if next.is_none() {
                            send([PLAYED, 0, 0, 0, 0], &[])?;
                        } else if next != Some(Ask::Pause) {
                            question = next;
                            continue;
                        }
                        played = true;
                        (End::Stop, at)
                    }
                    Err(e) => {
                        crate::log(&format!("Trim: can't play: {} ({:#010x})", e.message(), e.code().0));
                        send([PLAYED, 0, 1, 0, 0], &[])?;
                        played = true;
                        (End::Stop, from)
                    }
                }
            }
        };
        let mut look = || -> Result<()> {
            pictures.seek(time)?;
            let mut last = None;
            while let Some((at, sample)) = pictures.next()? {
                if end == End::Start {
                    return pictures.show(STARTS, time, at.min(time), &sample);
                }
                // The keyframe first, so there is something to see while dragging.
                if last.is_none() && !played {
                    pictures.show(SHOWS, 0, 0, &sample)?;
                }
                last = Some(sample);
                question = asked.try_iter().last();
                if question.is_some() {
                    return Ok(());
                }
                if at + pictures.frame * 3 / 2 >= time {
                    break;
                }
            }
            last.map_or(Ok(()), |sample| pictures.show(SHOWS, 0, 0, &sample))
        };
        if let Err(e) = look() {
            if !chip {
                return Err(e);
            }
            // Some video chips say they can and then don't.
            crate::log(&format!("Trim: without the video chip, because: {}", e.message()));
            chip = false;
            pictures = unsafe { open(clip, false, widest)? };
            question = Some(Ask::Look(end, time));
        }
    }
}

/// The name for an exported clip, next to the one it comes from or in a Trimmed subfolder when `own_folder` is on.
fn new_name(clip: &Path, own_folder: bool) -> PathBuf {
    let stem = clip.file_stem().unwrap_or_default().to_string_lossy();
    // Cut again: the mark is there already.
    let stem = stem.split_once(MARK).map_or(&*stem, |(before, _)| before);
    let parent = clip.parent().unwrap_or(Path::new("."));
    let folder = if own_folder && !parent.file_name().is_some_and(|n| n.eq_ignore_ascii_case(FOLDER)) {
        parent.join(FOLDER)
    } else {
        parent.to_path_buf()
    };
    let name = |end: &str| folder.join(format!("{stem}{MARK}{end}.mp4"));
    std::iter::once(name("")).chain((2..).map(|n| name(&format!(" ({n})")))).find(|p| !p.exists()).unwrap()
}

/// Makes a new clip of a part of another one, and tells about it. `volume` is for Crust's own sounds.
pub fn run(arguments: &[String], volume: u32, own_folder: bool) {
    let [start, stop, clip, rest @ ..] = arguments else { return };
    let (Ok(start), Ok(stop)) = (start.parse(), stop.parse()) else { return };
    let game_vol: u32 = rest.first().and_then(|s| s.parse().ok()).unwrap_or(100).min(200);
    let mic_vol: u32 = rest.get(1).and_then(|s| s.parse().ok()).unwrap_or(100).min(200);
    let replace = rest.get(2).is_some_and(|s| s == "replace");
    let clip = Path::new(clip);
    let playing = game::current().is_some();
    unsafe {
        // The game goes first, also on the drive.
        let _ = SetPriorityClass(GetCurrentProcess(), if playing { PROCESS_MODE_BACKGROUND_BEGIN } else { BELOW_NORMAL_PRIORITY_CLASS });
        crate::screens::be_sharp();
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    if playing || std::fs::metadata(clip).is_ok_and(|m| m.len() > 500_000_000) {
        toast::show(if playing { "Trimming your clip|Slower while you play" } else { "Trimming your clip" }, Look::On, None);
    }
    let made = cut(clip, start, stop, own_folder, game_vol, mic_vol, replace);
    let _ = unsafe { SetPriorityClass(GetCurrentProcess(), PROCESS_MODE_BACKGROUND_END) };
    let (text, look, notes) = match &made {
        Ok(_) => (if replace { "Clip replaced" } else { "Trimmed clip saved" }, Look::On, sound::SAVED),
        Err(e) => {
            crate::log(&format!("Trim: {e}"));
            ("Could not save the clip", Look::Problem, sound::PROBLEM)
        }
    };
    unsafe {
        // The list of clips may be open.
        if let Ok(settings) = FindWindowW(w!("CrustSettings"), None) {
            let _ = PostMessageW(Some(settings), crate::settings::WM_TRIMMED, WPARAM(0), LPARAM(0));
        }
    }
    let toast = toast::show(text, look, made.ok());
    sound::play(notes, volume);
    let _ = toast.join();
}

/// Exports a trimmed and optionally audio-remixed clip directly to `to` (used for Discord copies of edited clips).
pub fn export_to(clip: &Path, to: &Path, start: i64, stop: i64, game_vol: u32, mic_vol: u32) -> std::result::Result<(), String> {
    unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL).map_err(|e| e.message().to_string())? };
    let result = if game_vol == 100 && mic_vol == 100 {
        cut_file(clip, to, start, stop, None).map(|_| ())
    } else {
        export_remixed(clip, to, start, stop, game_vol, mic_vol)
    };
    let _ = unsafe { MFShutdown() };
    result
}

/// Safely replaces `target` with `replacement`, retrying briefly if Windows still holds a preview handle.
fn replace_file(target: &Path, replacement: &Path) -> std::result::Result<(), String> {
    let mut backup = target.as_os_str().to_owned();
    backup.push(".bak");
    let backup = PathBuf::from(backup);
    let mut moved = Err(std::io::Error::other(""));
    for _ in 0..15 {
        moved = std::fs::rename(target, &backup);
        if moved.is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    moved.map_err(|_| "Could not replace the original clip. Close it in other apps first.".to_string())?;
    if let Err(e) = std::fs::rename(replacement, target) {
        let _ = std::fs::rename(&backup, target);
        return Err(e.to_string());
    }
    let _ = std::fs::remove_file(&backup);
    Ok(())
}

fn cut(clip: &Path, start: i64, stop: i64, own_folder: bool, game_vol: u32, mic_vol: u32, replace: bool) -> std::result::Result<PathBuf, String> {
    let to = if replace {
        let mut temp = clip.as_os_str().to_owned();
        temp.push(".replace.mp4");
        PathBuf::from(temp)
    } else {
        new_name(clip, own_folder)
    };
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL).map_err(|e| e.message().to_string())? };
    let result = if game_vol == 100 && mic_vol == 100 {
        cut_file(clip, &to, start, stop, None).and_then(|from| {
            let mut part_temps = Vec::new();
            for (old, new) in mp4::part_names(clip).iter().zip(mp4::part_names(&to)).filter(|(old, _)| old.exists()) {
                // The clip itself matters more.
                if let Err(e) = cut_file(old, &new, start, stop, Some(from)) {
                    crate::log(&format!("Trim: sound file: {e}"));
                } else if replace {
                    part_temps.push((old.clone(), new));
                }
            }
            if replace {
                replace_file(clip, &to)?;
                for (old, new) in part_temps {
                    if let Err(e) = replace_file(&old, &new) {
                        let _ = std::fs::remove_file(&new);
                        crate::log(&format!("Trim: replace sound file: {e}"));
                    }
                }
                let _ = std::fs::remove_file(crate::small::copy_name(clip));
                Ok(clip.to_path_buf())
            } else {
                Ok(to.clone())
            }
        })
    } else {
        export_remixed(clip, &to, start, stop, game_vol, mic_vol).and_then(|()| {
            if replace {
                replace_file(clip, &to)?;
                let _ = std::fs::remove_file(crate::small::copy_name(clip));
                for part in mp4::part_names(clip) {
                    let _ = std::fs::remove_file(part);
                }
                Ok(clip.to_path_buf())
            } else {
                Ok(to.clone())
            }
        })
    };
    if result.is_err() && replace {
        let _ = std::fs::remove_file(&to);
    }
    let _ = unsafe { MFShutdown() };
    result
}

/// Mixes 16-bit stereo PCM frames from game and optional mic buffers with independent volume scaling (0..=200%).
fn mix_pcm(game: &[u8], mic: &[u8], game_vol: u32, mic_vol: u32) -> Vec<u8> {
    let len = game.len().max(mic.len()) & !1;
    let mut out = Vec::with_capacity(len);
    for i in (0..len).step_by(2) {
        let g = game.get(i..i + 2).map_or(0, |b| i16::from_le_bytes([b[0], b[1]]) as i32);
        let m = mic.get(i..i + 2).map_or(0, |b| i16::from_le_bytes([b[0], b[1]]) as i32);
        let mixed = (g * game_vol as i32 / 100 + m * mic_vol as i32 / 100).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
        out.extend_from_slice(&mixed.to_le_bytes());
    }
    out
}

/// Decodes one PCM audio stream between `[start, stop)` into contiguous 48 kHz 16-bit stereo bytes.
unsafe fn decode_pcm(path: &Path, stream: u32, start: i64, stop: i64) -> Result<Vec<u8>> {
    unsafe {
        let reader = open_pcm_reader(path, stream)?;
        reader.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(start.max(0)))?;
        let mut bytes = Vec::new();
        loop {
            let (mut flags, mut time, mut sample) = (0, 0, None);
            reader.ReadSample(stream, 0, None, Some(&mut flags), Some(&mut time), Some(&mut sample))?;
            if let Some(sample) = sample {
                if time >= stop {
                    break;
                }
                let buffer = sample.ConvertToContiguousBuffer()?;
                let (mut ptr, mut len) = (std::ptr::null_mut(), 0);
                buffer.Lock(&mut ptr, None, Some(&mut len))?;
                let slice = std::slice::from_raw_parts(ptr, len as usize);
                // Trim leading samples before `start` and trailing samples after `stop`.
                let skip = if time < start { ((start - time) * RATE / SECOND) as usize * BLOCK as usize } else { 0 };
                let keep_end = if time + sample.GetSampleDuration().unwrap_or(0) > stop {
                    ((stop - time).max(0) * RATE / SECOND) as usize * BLOCK as usize
                } else {
                    slice.len()
                };
                if skip < keep_end.min(slice.len()) {
                    bytes.extend_from_slice(&slice[skip..keep_end.min(slice.len())]);
                }
                let _ = buffer.Unlock();
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                break;
            }
        }
        Ok(bytes)
    }
}

/// Exports a trimmed clip with lossless video copy and freshly remixed AAC audio.
fn export_remixed(clip: &Path, to: &Path, start: i64, stop: i64, game_vol: u32, mic_vol: u32) -> std::result::Result<(), String> {
    let mut part = to.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    let made = unsafe { export_remixed_inner(clip, &part, start, stop, game_vol, mic_vol) }
        .map_err(|e| format!("{} ({:#010x})", e.message(), e.code().0))
        .and_then(|()| std::fs::rename(&part, to).map_err(|e| e.to_string()));
    if made.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    made
}

/// Writes pre-mixed 48 kHz 16-bit stereo PCM into a sink writer's audio stream in 100 ms chunks.
unsafe fn write_pcm_chunks(writer: &IMFSinkWriter, track: u32, pcm: &[u8]) -> Result<()> {
    let chunk_bytes = (RATE / 10 * BLOCK) as usize;
    let mut offset = 0usize;
    let mut pts = 0i64;
    while offset < pcm.len() {
        let end = (offset + chunk_bytes).min(pcm.len());
        let slice = &pcm[offset..end];
        let dur = (slice.len() / BLOCK as usize) as i64 * SECOND / RATE;
        let sample = mp4::sample(pts, dur, true, slice)?;
        unsafe { writer.WriteSample(track, &sample)? };
        pts += dur;
        offset = end;
    }
    Ok(())
}

/// Builds the mixed PCM audio for `[from, stop)` using multi-track streams, separate files, or the single audio stream.
unsafe fn build_mixed_audio(clip: &Path, streams: &[u32], from: i64, stop: i64, game_vol: u32, mic_vol: u32) -> Result<Option<Vec<u8>>> {
    let parts = mp4::part_names(clip);
    if streams.len() >= 3 {
        let game = if game_vol > 0 { unsafe { decode_pcm(clip, streams[1], from, stop)? } } else { Vec::new() };
        let mic = if mic_vol > 0 { unsafe { decode_pcm(clip, streams[0], from, stop)? } } else { Vec::new() };
        Ok(Some(mix_pcm(&game, &mic, game_vol, mic_vol)))
    } else if parts[0].exists() && parts[1].exists() {
        let first = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
        let game = if game_vol > 0 { unsafe { decode_pcm(&parts[0], first, from, stop)? } } else { Vec::new() };
        let mic = if mic_vol > 0 { unsafe { decode_pcm(&parts[1], first, from, stop)? } } else { Vec::new() };
        Ok(Some(mix_pcm(&game, &mic, game_vol, mic_vol)))
    } else if let Some(&s) = streams.last() {
        let game = if game_vol > 0 { unsafe { decode_pcm(clip, s, from, stop)? } } else { Vec::new() };
        Ok(Some(mix_pcm(&game, &[], game_vol, 0)))
    } else {
        Ok(None)
    }
}

/// Copies the original video stream losslessly and writes freshly mixed AAC audio.
unsafe fn export_remixed_inner(clip: &Path, to: &Path, start: i64, stop: i64, game_vol: u32, mic_vol: u32) -> Result<()> {
    unsafe {
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(clip), None)?;
        let audio = audio_streams(&reader);
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        reader.SetStreamSelection(VIDEO, true)?;
        let vtype = reader.GetNativeMediaType(VIDEO, 0)?;

        let mut attrs = None;
        MFCreateAttributes(&mut attrs, 2)?;
        let attrs = attrs.unwrap();
        attrs.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;
        attrs.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
        let writer = MFCreateSinkWriterFromURL(&HSTRING::from(to), None, &attrs)?;
        let vtrack = writer.AddStream(&vtype)?;
        writer.SetInputMediaType(vtrack, &vtype, None)?;
        let atrack = (!audio.is_empty()).then(|| mp4::add_sound(&writer, 24_000)).transpose()?;

        reader.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(start))?;
        writer.BeginWriting()?;
        let mut zero = None;
        loop {
            let (mut flags, mut time, mut sample) = (0, 0, None);
            reader.ReadSample(VIDEO, 0, None, Some(&mut flags), Some(&mut time), Some(&mut sample))?;
            if let Some(sample) = sample {
                let decode = sample.GetUINT64(&MFSampleExtension_DecodeTimestamp).map_or(time, |t| t as i64);
                if decode >= stop {
                    break;
                }
                if zero.is_none() {
                    if !is_key(&sample) {
                        continue;
                    }
                    zero = Some(time.min(decode));
                }
                let z = zero.unwrap();
                sample.SetSampleTime(time - z)?;
                if sample.GetUINT64(&MFSampleExtension_DecodeTimestamp).is_ok() {
                    sample.SetUINT64(&MFSampleExtension_DecodeTimestamp, (decode - z) as u64)?;
                }
                writer.WriteSample(vtrack, &sample)?;
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                break;
            }
        }
        let from = zero.ok_or_else(|| Error::from(MF_E_INVALIDMEDIATYPE))?;
        if let Some(atrack) = atrack
            && let Some(pcm) = build_mixed_audio(clip, &audio, from, stop, game_vol, mic_vol)?
        {
            write_pcm_chunks(&writer, atrack, &pcm)?;
        }
        writer.Finalize()
    }
}

/// Gets its real name when it is complete.
pub fn cut_file(from: &Path, to: &Path, start: i64, stop: i64, zero: Option<i64>) -> std::result::Result<i64, String> {
    let mut part = to.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    let made = unsafe { copy(from, &part, start, stop, zero) }.map_err(|e| format!("{} ({:#010x})", e.message(), e.code().0));
    let made = made.and_then(|zero| std::fs::rename(&part, to).map(|_| zero).map_err(|e| e.to_string()));
    if made.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    made
}

fn is_key(sample: &IMFSample) -> bool {
    unsafe { sample.GetUINT32(&MFSampleExtension_CleanPoint) }.is_ok_and(|k| k != 0)
}

/// Copies the video and sound between two times into a new file, from the last keyframe before the start.
/// `zero` is the time that becomes 0, for sound without video. Returns that time.
#[allow(non_upper_case_globals)] // Windows' own names
unsafe fn copy(from: &Path, to: &Path, start: i64, stop: i64, mut zero: Option<i64>) -> Result<i64> {
    unsafe {
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(from), None)?;
        let mut attributes = None;
        MFCreateAttributes(&mut attributes, 1)?;
        let attributes = attributes.unwrap();
        // The name does not tell yet. Writing may slow down reading, or a slow drive would fill the memory.
        attributes.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;
        let writer = MFCreateSinkWriterFromURL(&HSTRING::from(to), None, &attributes)?;

        // For every track of the clip: its number in the new file and whether it is video. None once it is done.
        let streams: Vec<u32> = (0..).take_while(|s| reader.GetNativeMediaType(*s, 0).is_ok()).collect();
        let mut tracks = vec![None; streams.len()];
        // Windows lists them the other way around. The sound with everything must come first again.
        for stream in streams.into_iter().rev() {
            let kind = reader.GetNativeMediaType(stream, 0)?;
            let video = match kind.GetGUID(&MF_MT_MAJOR_TYPE)? {
                MFMediaType_Video => true,
                MFMediaType_Audio => false,
                _ => {
                    reader.SetStreamSelection(stream, false)?;
                    continue;
                }
            };
            reader.SetStreamSelection(stream, true)?;
            // Same type in and out: it is copied, not encoded again.
            let track = writer.AddStream(&kind)?;
            writer.SetInputMediaType(track, &kind, None)?;
            tracks[stream as usize] = Some((track, video));
        }
        // The video goes to the keyframe before the time asked for, but the sound to that time itself. So the keyframe is
        // looked up first, and then both go there. A little later, or rounding could end at the keyframe before it.
        let mut first = zero.unwrap_or(start);
        if zero.is_none() {
            reader.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(start))?;
            let mut flags = 0;
            while flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 == 0 {
                let (mut time, mut sample) = (0, None);
                reader.ReadSample(VIDEO, 0, None, Some(&mut flags), Some(&mut time), Some(&mut sample))?;
                if sample.is_some_and(|s| is_key(&s)) {
                    first = time.min(start) + 1_000;
                    break;
                }
            }
        }
        reader.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(first))?;
        writer.BeginWriting()?;

        let write = |track: u32, video: bool, time: i64, sample: &IMFSample, zero: i64| -> Result<()> {
            let time = time - zero;
            // Sound that is mostly from before the first picture.
            if !video && time < -sample.GetSampleDuration().unwrap_or(0) / 2 {
                return Ok(());
            }
            sample.SetSampleTime(time.max(0))?;
            if let Ok(decode) = sample.GetUINT64(&MFSampleExtension_DecodeTimestamp) {
                sample.SetUINT64(&MFSampleExtension_DecodeTimestamp, (decode as i64 - zero).max(0) as u64)?;
            }
            writer.WriteSample(track, sample)
        };
        // Sound that came before the first picture.
        let mut early = Vec::new();
        while tracks.iter().any(Option::is_some) {
            let (mut stream, mut flags, mut time, mut sample) = (0, 0, 0, None);
            let all = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
            reader.ReadSample(all, 0, Some(&mut stream), Some(&mut flags), Some(&mut time), Some(&mut sample))?;
            let Some((track, video)) = tracks[stream as usize] else { continue };
            if let Some(sample) = sample {
                // Pictures can be in another order than they are shown in. Cut in the order they are stored in, all that
                // the last ones need is there.
                let decode = sample.GetUINT64(&MFSampleExtension_DecodeTimestamp).map_or(time, |t| t as i64);
                if decode >= stop {
                    tracks[stream as usize] = None;
                    reader.SetStreamSelection(stream, false)?;
                    continue;
                }
                if video && zero.is_none() {
                    // Windows sometimes starts a few pictures too early. Without their keyframe they are useless.
                    if !is_key(&sample) {
                        continue;
                    }
                    zero = Some(time.min(decode));
                    for (track, time, sample) in early.drain(..) {
                        write(track, false, time, &sample, zero.unwrap())?;
                    }
                }
                match zero {
                    Some(zero) => write(track, video, time, &sample, zero)?,
                    None => early.push((track, time, sample)),
                }
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                tracks[stream as usize] = None;
            }
        }
        writer.Finalize()?;
        zero.ok_or_else(|| MF_E_INVALIDMEDIATYPE.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cut_clip_gets_a_free_name() {
        let folder = std::env::temp_dir().join(format!("crust-trim-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let clip = folder.join("GAME 1.mp4");
        assert_eq!(new_name(&clip, false), folder.join("GAME 1 trimmed.mp4"));
        std::fs::write(folder.join("GAME 1 trimmed.mp4"), "").unwrap();
        for from in [&clip, &folder.join("GAME 1 trimmed.mp4"), &folder.join("GAME 1 trimmed (2).mp4")] {
            assert_eq!(new_name(from, false), folder.join("GAME 1 trimmed (2).mp4"));
        }
        let trimmed = folder.join(FOLDER);
        assert_eq!(new_name(&clip, true), trimmed.join("GAME 1 trimmed.mp4"));
        std::fs::create_dir_all(&trimmed).unwrap();
        std::fs::write(trimmed.join("GAME 1 trimmed.mp4"), "").unwrap();
        assert_eq!(new_name(&clip, true), trimmed.join("GAME 1 trimmed (2).mp4"));
        // Cutting a clip that is already in Trimmed does not nest another Trimmed folder.
        assert_eq!(new_name(&trimmed.join("GAME 1 trimmed.mp4"), true), trimmed.join("GAME 1 trimmed (2).mp4"));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn questions_are_read() {
        assert_eq!(Ask::read("start 5"), Some(Ask::Look(End::Start, 5)));
        assert_eq!(Ask::read("seek 42"), Some(Ask::Seek(42)));
        assert_eq!(Ask::read("vol 50"), Some(Ask::Volume(50, 100)));
        assert_eq!(Ask::read("vol 150 40"), Some(Ask::Volume(150, 40)));
        assert_eq!(Ask::read("play 5 90"), Some(Ask::Play(5, 90)));
        assert_eq!(Ask::read("pause"), Some(Ask::Pause));
        assert_eq!(fit((1440, 1080), (1600, 900)), (1200, 900));
        assert!(["", "play 5", "stop x", "jump 3"].iter().all(|l| Ask::read(l).is_none()));
    }

    #[test]
    fn replace_file_swaps_safely() {
        let folder = std::env::temp_dir().join(format!("crust-replace-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let target = folder.join("clip.mp4");
        let fresh = folder.join("clip.mp4.replace.mp4");
        std::fs::write(&target, b"old").unwrap();
        std::fs::write(&fresh, b"new-trimmed").unwrap();
        replace_file(&target, &fresh).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"new-trimmed");
        assert!(!fresh.exists());
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn audio_mix_clamps_and_scales() {
        let g = 20_000i16.to_le_bytes();
        let m = 20_000i16.to_le_bytes();
        let mixed = mix_pcm(&g, &m, 100, 100);
        assert_eq!(i16::from_le_bytes([mixed[0], mixed[1]]), i16::MAX);
        let muted = mix_pcm(&g, &m, 0, 50);
        assert_eq!(i16::from_le_bytes([muted[0], muted[1]]), 10_000);
    }

    #[test]
    fn remixed_audio_export_writes_valid_mp4() {
        let folder = std::env::temp_dir().join(format!("crust-remix-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let clip = folder.join("src.mp4");
        let out = folder.join("out.mp4");
        let video = crate::buffer::VideoFormat {
            width: 64,
            height: 64,
            fps: 10,
            bitrate: 100_000,
            hevc: false,
            header: vec![0, 0, 0, 1, 0x67, 0x42, 0xC0, 0x0A, 0xDA, 0x11, 0xA1, 0, 0, 3, 0, 1, 0, 0, 3, 0, 0x14, 0x8F, 0x12, 0x26, 0xA0, 0, 0, 0, 1, 0x68, 0xCE, 0x0F, 0xC8],
        };
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_FULL).unwrap();
            let mut writer = mp4::Mp4Writer::new(&clip, &video, crate::config::Apart::No).unwrap();
            for i in 0..10 {
                let pts = i * SECOND / 10;
                writer.write_video(&crate::buffer::Packet { pts, key: i % 5 == 0, data: vec![0, 0, 0, 1, 0x65, 0x88, 0x84].into() }).unwrap();
                let data = vec![0u8; (RATE / 10 * BLOCK) as usize];
                writer.write_audio(&(crate::buffer::Packet { pts, key: false, data: data.into() }, None)).unwrap();
            }
            writer.finish().unwrap();
            export_remixed(&clip, &out, 0, SECOND, 50, 100).unwrap();
            assert!(out.exists() && std::fs::metadata(&out).unwrap().len() > 0);
            let _ = MFShutdown();
        }
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// CRUST_CLIP, CRUST_START and CRUST_STOP in seconds. Makes the new clip next to it.
    #[test]
    #[ignore = "needs a clip"]
    fn cut_a_clip() {
        let seconds = |name: &str| (std::env::var(name).unwrap().parse::<f64>().unwrap() * SECOND as f64) as i64;
        let clip = PathBuf::from(std::env::var("CRUST_CLIP").unwrap());
        let began = std::time::Instant::now();
        println!("made {:?} in {:?}", cut(&clip, seconds("CRUST_START"), seconds("CRUST_STOP"), false, 100, 100, false).unwrap(), began.elapsed());
    }

    #[test]
    fn the_settings_get_what_the_other_process_sends() {
        let bytes = |m: Message| m.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>();
        let sent = [bytes([OPENED, 900, 0, 0, 0]), bytes([STARTS, 70, 60, 2, 1]), vec![9; 8], bytes([STARTS, 80, 60, 0, 0])].concat();
        let view = Mutex::new(View { start: 70, ..Default::default() });
        receive(&sent[..], &view, |_| {});
        let v = view.lock().unwrap();
        // The last one is about a start that was left again.
        assert_eq!((v.length, v.stop, v.start, v.picture.is_some(), v.failed), (900, 900, 60, true, false));
        drop(v);
        let view = Mutex::new(View { start: 70, held: true, ..Default::default() });
        receive(&sent[..], &view, |_| {});
        assert_eq!(view.lock().unwrap().start, 70, "it stays under the mouse");
        let sent = [bytes([PLAYS, 40, (16 << 32) | 9, 77, 0]), bytes([PLAYED, 0, 0, 0, 0]), bytes([PLAYS, 50, 0, 0, 0])].concat();
        let view = Mutex::new(View { length: 900, playing: true, ..Default::default() });
        receive(&sent[..40], &view, |_| {});
        let (at, video) = { let v = view.lock().unwrap(); (v.at, v.video) };
        assert_eq!((at, video), (Some(40), Some((77, [16, 9]))));
        receive(&sent[40..], &view, |_| {});
        let v = view.lock().unwrap();
        assert_eq!((v.playing, v.at), (false, None), "a late picture doesn't start it again");
        drop(v);
        let view = Mutex::new(View::default());
        receive(&[][..], &view, |_| {});
        assert!(view.lock().unwrap().failed);
    }
}
