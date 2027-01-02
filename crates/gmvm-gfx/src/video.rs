#[cfg(not(target_arch = "wasm32"))]
use crate::audio::{AudioOutput, SAMPLE_RATE};
#[cfg(not(target_arch = "wasm32"))]
use crate::graphics::Canvas;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};

#[cfg(not(target_arch = "wasm32"))]
use std::io::Read;
#[cfg(not(target_arch = "wasm32"))]
use std::process::{Child, Command, Stdio};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::{Arc, mpsc};
#[cfg(not(target_arch = "wasm32"))]
use std::thread::{self, JoinHandle};

pub const VIDEO_STATUS_CLOSED: i32 = 0;
pub const VIDEO_STATUS_PREPARING: i32 = 1;
pub const VIDEO_STATUS_PLAYING: i32 = 2;
pub const VIDEO_STATUS_PAUSED: i32 = 3;

#[cfg(not(target_arch = "wasm32"))]
struct DesktopDecoder {
    path: PathBuf,
    width: u32,
    height: u32,
    child: Child,
    rx: Option<mpsc::Receiver<Vec<u8>>>,
    stop: Arc<AtomicBool>,
    reader: Option<JoinHandle<()>>,
    frame_index: u64,
    eof: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl DesktopDecoder {
    fn spawn(path: PathBuf, width: u32, height: u32, start_sec: f64) -> Option<Self> {
        let frame_bytes = (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(4)?;
        if frame_bytes == 0 || frame_bytes > 64 * 1024 * 1024 {
            return None;
        }
        let mut cmd = Command::new("ffmpeg");
        cmd.arg("-nostdin").arg("-v").arg("error");
        if start_sec > 0.001 {
            cmd.arg("-ss").arg(format!("{start_sec:.3}"));
        }
        cmd.arg("-i")
            .arg(&path)
            .arg("-f")
            .arg("rawvideo")
            .arg("-pix_fmt")
            .arg("rgba")
            .arg("-")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = cmd.spawn().ok()?;
        let mut stdout = child.stdout.take()?;
        let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(4);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        let reader = thread::spawn(move || {
            let mut buf = vec![0u8; frame_bytes];
            while !stop_flag.load(Ordering::Relaxed) {
                let mut filled = 0usize;
                while filled < frame_bytes {
                    match stdout.read(&mut buf[filled..]) {
                        Ok(0) => return,
                        Ok(n) => filled += n,
                        Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => return,
                    }
                }
                if tx.send(buf.clone()).is_err() {
                    return;
                }
            }
        });
        Some(Self {
            path,
            width,
            height,
            child,
            rx: Some(rx),
            stop,
            reader: Some(reader),
            frame_index: 0,
            eof: false,
        })
    }

    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.rx.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(handle) = self.reader.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for DesktopDecoder {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct DesktopAudioDecoder {
    child: Child,
    stop: Arc<AtomicBool>,
    reader: Option<JoinHandle<()>>,
    audio_output: AudioOutput,
}

#[cfg(not(target_arch = "wasm32"))]
impl DesktopAudioDecoder {
    fn spawn(path: PathBuf, start_sec: f64, audio_output: AudioOutput) -> Option<Self> {
        let mut cmd = Command::new("ffmpeg");
        cmd.arg("-nostdin").arg("-v").arg("error");
        if start_sec > 0.001 {
            cmd.arg("-ss").arg(format!("{start_sec:.3}"));
        }
        cmd.arg("-i")
            .arg(&path)
            .arg("-vn")
            .arg("-sn")
            .arg("-dn")
            .arg("-f")
            .arg("f32le")
            .arg("-ac")
            .arg("2")
            .arg("-ar")
            .arg(SAMPLE_RATE.to_string())
            .arg("-")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = cmd.spawn().ok()?;
        let mut stdout = child.stdout.take()?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        let out_clone = audio_output.clone();
        let reader = thread::spawn(move || {
            let mut raw = [0u8; 8192];
            let mut carry = 0usize;
            let mut samples = Vec::with_capacity(2048);
            while !stop_flag.load(Ordering::Relaxed) {
                match stdout.read(&mut raw[carry..]) {
                    Ok(0) => break,
                    Ok(n) => {
                        let total = carry + n;
                        let aligned = total & !7;
                        samples.clear();
                        for chunk in raw[..aligned].chunks_exact(4) {
                            samples
                                .push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
                        }
                        carry = total - aligned;
                        if carry > 0 {
                            raw.copy_within(aligned..total, 0);
                        }
                        if !samples.is_empty() {
                            while !stop_flag.load(Ordering::Relaxed) {
                                if out_clone.video_push_samples(&samples) {
                                    break;
                                }
                                thread::sleep(std::time::Duration::from_millis(5));
                            }
                        }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
        });
        Some(Self {
            child,
            stop,
            reader: Some(reader),
            audio_output,
        })
    }

    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(handle) = self.reader.take() {
            let _ = handle.join();
        }
        self.audio_output.video_clear();
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for DesktopAudioDecoder {
    fn drop(&mut self) {
        self.shutdown();
    }
}

pub struct VideoState {
    pub status: i32,
    pub volume: f64,
    pub looping: bool,
    pub position_ms: f64,
    pub duration_ms: f64,
    pub surface_id: i32,
    pub width: u32,
    pub height: u32,
    #[cfg(not(target_arch = "wasm32"))]
    pub fps: f64,
    pub has_frame: bool,
    pub pending_events: VecDeque<&'static str>,
    #[cfg(not(target_arch = "wasm32"))]
    decoder: Option<DesktopDecoder>,
    #[cfg(not(target_arch = "wasm32"))]
    audio_decoder: Option<DesktopAudioDecoder>,
    #[cfg(not(target_arch = "wasm32"))]
    audio_output: Option<AudioOutput>,
    #[cfg(target_arch = "wasm32")]
    pub pending_commands: VecDeque<String>,
}

impl Default for VideoState {
    fn default() -> Self {
        Self {
            status: VIDEO_STATUS_CLOSED,
            volume: 1.0,
            looping: false,
            position_ms: 0.0,
            duration_ms: 0.0,
            surface_id: -1,
            width: 0,
            height: 0,
            #[cfg(not(target_arch = "wasm32"))]
            fps: 24.0,
            has_frame: false,
            pending_events: VecDeque::new(),
            #[cfg(not(target_arch = "wasm32"))]
            decoder: None,
            #[cfg(not(target_arch = "wasm32"))]
            audio_decoder: None,
            #[cfg(not(target_arch = "wasm32"))]
            audio_output: None,
            #[cfg(target_arch = "wasm32")]
            pending_commands: VecDeque::new(),
        }
    }
}

impl VideoState {
    pub fn open(
        &mut self,
        root: &Path,
        bundle: &Path,
        raw_path: &str,
        #[cfg(not(target_arch = "wasm32"))] audio_output: AudioOutput,
    ) -> i32 {
        self.close_internal(false);
        self.volume = 1.0;
        self.position_ms = 0.0;
        self.duration_ms = 0.0;
        self.has_frame = false;

        let Some(resolved) = resolve_video_path(root, bundle, raw_path) else {
            self.status = VIDEO_STATUS_CLOSED;
            self.pending_events.push_back("video_start");
            self.pending_events.push_back("video_end");
            return -1;
        };

        #[cfg(not(target_arch = "wasm32"))]
        {
            let (w, h, fps, duration_ms) = probe_video(&resolved).unwrap_or((1280, 720, 24.0, 0.0));
            if let Some(decoder) = DesktopDecoder::spawn(resolved.clone(), w, h, 0.0) {
                audio_output.video_reset(SAMPLE_RATE, self.volume, true);
                let audio_decoder = DesktopAudioDecoder::spawn(resolved, 0.0, audio_output.clone());
                self.width = w;
                self.height = h;
                self.fps = fps;
                self.duration_ms = duration_ms;
                self.status = VIDEO_STATUS_PREPARING;
                self.decoder = Some(decoder);
                self.audio_decoder = audio_decoder;
                self.audio_output = Some(audio_output);
                0
            } else {
                self.status = VIDEO_STATUS_CLOSED;
                self.pending_events.push_back("video_start");
                self.pending_events.push_back("video_end");
                -1
            }
        }

        #[cfg(target_arch = "wasm32")]
        {
            let vfs_path = resolved.to_string_lossy().replace('\\', "/");
            self.status = VIDEO_STATUS_PREPARING;
            self.pending_commands.push_back(format!("open:{vfs_path}"));
            0
        }
    }

    pub fn close(&mut self) -> Option<i32> {
        self.close_internal(true)
    }

    fn close_internal(&mut self, notify_web: bool) -> Option<i32> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = notify_web;
            self.decoder = None;
            self.audio_decoder = None;
            if let Some(out) = self.audio_output.as_ref() {
                out.video_clear();
            }
        }
        #[cfg(target_arch = "wasm32")]
        if notify_web && self.status != VIDEO_STATUS_CLOSED {
            self.pending_commands.push_back("close".to_string());
        }
        self.status = VIDEO_STATUS_CLOSED;
        self.position_ms = 0.0;
        self.has_frame = false;
        self.pending_events.clear();
        let old_surface = (self.surface_id >= 0).then_some(self.surface_id);
        self.surface_id = -1;
        old_surface
    }

    pub fn pause(&mut self) {
        if self.status == VIDEO_STATUS_PLAYING {
            self.status = VIDEO_STATUS_PAUSED;
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(out) = self.audio_output.as_ref() {
                out.video_set_paused(true);
            }
            #[cfg(target_arch = "wasm32")]
            self.pending_commands.push_back("pause".to_string());
        }
    }

    pub fn resume(&mut self) {
        if self.status == VIDEO_STATUS_PAUSED {
            self.status = VIDEO_STATUS_PLAYING;
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(out) = self.audio_output.as_ref() {
                out.video_set_paused(false);
            }
            #[cfg(target_arch = "wasm32")]
            self.pending_commands.push_back("resume".to_string());
        }
    }

    pub fn set_looping(&mut self, looping: bool) {
        self.looping = looping;
        #[cfg(target_arch = "wasm32")]
        self.pending_commands
            .push_back(format!("loop:{}", u8::from(looping)));
    }

    pub fn set_volume(&mut self, volume: f64) {
        self.volume = volume.clamp(0.0, 1.0);
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(out) = self.audio_output.as_ref() {
            out.video_set_gain(self.volume);
        }
        #[cfg(target_arch = "wasm32")]
        self.pending_commands
            .push_back(format!("volume:{:.4}", self.volume));
    }

    pub fn seek_to(&mut self, ms: f64) {
        let clamped = if self.duration_ms > 0.0 {
            ms.clamp(0.0, self.duration_ms)
        } else {
            ms.max(0.0)
        };
        self.position_ms = clamped;
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Some(old) = self.decoder.take() {
                let path = old.path.clone();
                let w = old.width;
                let h = old.height;
                drop(old);
                self.audio_decoder = None;
                let start_sec = clamped / 1000.0;
                if let Some(mut next) = DesktopDecoder::spawn(path.clone(), w, h, start_sec) {
                    next.frame_index = (start_sec * self.fps).floor().max(0.0) as u64;
                    self.decoder = Some(next);
                    if let Some(out) = self.audio_output.as_ref() {
                        out.video_reset(
                            SAMPLE_RATE,
                            self.volume,
                            self.status != VIDEO_STATUS_PLAYING,
                        );
                        self.audio_decoder =
                            DesktopAudioDecoder::spawn(path, start_sec, out.clone());
                    }
                }
            }
        }
        #[cfg(target_arch = "wasm32")]
        self.pending_commands
            .push_back(format!("seek:{clamped:.2}"));
    }

    pub fn draw_status(&self) -> i32 {
        if matches!(self.status, VIDEO_STATUS_PLAYING | VIDEO_STATUS_PAUSED)
            && self.has_frame
            && self.surface_id >= 0
        {
            0
        } else {
            -1
        }
    }

    /// Advances desktop video decoding by `dt_ms` and uploads the current RGBA frame into `surface`.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn advance_desktop<F>(&mut self, dt_ms: f64, mut ensure_surface: F)
    where
        F: FnMut(i32, u32, u32) -> Option<(i32, *mut Canvas)>,
    {
        if !matches!(self.status, VIDEO_STATUS_PREPARING | VIDEO_STATUS_PLAYING) {
            return;
        }
        let Some(decoder) = self.decoder.as_mut() else {
            return;
        };
        let w = decoder.width;
        let h = decoder.height;
        let expected_len = w as usize * h as usize * 4;
        let mut latest_frame: Option<Vec<u8>> = None;

        if self.status == VIDEO_STATUS_PREPARING {
            if let Some(rx) = decoder.rx.as_ref() {
                match rx.recv() {
                    Ok(frame) => {
                        latest_frame = Some(frame);
                        decoder.frame_index = 0;
                        self.status = VIDEO_STATUS_PLAYING;
                        if let Some(out) = self.audio_output.as_ref() {
                            out.video_set_paused(false);
                        }
                        self.pending_events.push_back("video_start");
                    }
                    Err(_) => {
                        decoder.eof = true;
                        self.decoder = None;
                        self.audio_decoder = None;
                        self.status = VIDEO_STATUS_CLOSED;
                        self.pending_events.push_back("video_start");
                        self.pending_events.push_back("video_end");
                        return;
                    }
                }
            }
        } else {
            self.position_ms += dt_ms.max(0.0);
            let target_frame = ((self.position_ms / 1000.0) * self.fps).floor().max(0.0) as u64;
            while decoder.frame_index < target_frame && !decoder.eof {
                let next = decoder.rx.as_ref().map(|rx| rx.recv());
                match next {
                    Some(Ok(frame)) => {
                        latest_frame = Some(frame);
                        decoder.frame_index += 1;
                    }
                    _ => {
                        decoder.eof = true;
                    }
                }
            }
            if decoder.eof && (self.duration_ms <= 0.0 || self.position_ms >= self.duration_ms) {
                if self.looping {
                    let path = decoder.path.clone();
                    self.decoder = None;
                    self.audio_decoder = None;
                    self.position_ms = 0.0;
                    if let Some(out) = self.audio_output.as_ref() {
                        out.video_reset(SAMPLE_RATE, self.volume, true);
                        self.audio_decoder =
                            DesktopAudioDecoder::spawn(path.clone(), 0.0, out.clone());
                    }
                    if let Some(mut restarted) = DesktopDecoder::spawn(path, w, h, 0.0) {
                        if let Some(Ok(frame)) = restarted.rx.as_ref().map(|rx| rx.recv()) {
                            latest_frame = Some(frame);
                            restarted.frame_index = 0;
                            if let Some(out) = self.audio_output.as_ref() {
                                out.video_set_paused(false);
                            }
                        }
                        self.decoder = Some(restarted);
                    }
                } else {
                    self.decoder = None;
                    self.audio_decoder = None;
                    self.status = VIDEO_STATUS_CLOSED;
                    self.has_frame = false;
                    self.pending_events.push_back("video_end");
                    return;
                }
            }
        }

        if let Some(frame) = latest_frame {
            if frame.len() == expected_len {
                if let Some((surf_id, canvas_ptr)) = ensure_surface(self.surface_id, w, h) {
                    self.surface_id = surf_id;
                    // SAFETY: `ensure_surface` returns a valid unique `&mut Canvas` pointer owned by
                    // `RenderState` for the duration of this immediate copy.
                    unsafe {
                        let canvas = &mut *canvas_ptr;
                        if canvas.pixels().len() == frame.len() {
                            canvas.pixels_mut().copy_from_slice(&frame);
                            self.has_frame = true;
                        }
                    }
                }
            }
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub fn push_web_meta(&mut self, width: u32, height: u32, duration_ms: f64) {
        if self.status == VIDEO_STATUS_CLOSED {
            return;
        }
        self.width = width;
        self.height = height;
        if duration_ms.is_finite() && duration_ms > 0.0 {
            self.duration_ms = duration_ms;
        }
        if self.status == VIDEO_STATUS_PREPARING {
            self.status = VIDEO_STATUS_PLAYING;
            self.pending_events.push_back("video_start");
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub fn push_web_ended(&mut self) {
        if self.status != VIDEO_STATUS_CLOSED {
            self.status = VIDEO_STATUS_CLOSED;
            self.has_frame = false;
            self.pending_events.push_back("video_end");
        }
    }
}

fn resolve_video_path(root: &Path, bundle: &Path, raw: &str) -> Option<PathBuf> {
    let cleaned = raw.trim().replace('\\', "/");
    let rel = cleaned.trim_start_matches("./").trim_start_matches('/');
    if rel.is_empty() {
        return None;
    }
    for base in [root, bundle] {
        let candidate = base.join(rel);
        if crate::vfs::is_file(&candidate) {
            return Some(candidate);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(found) = find_case_insensitive(base, Path::new(rel)) {
            return Some(found);
        }
    }
    None
}

#[cfg(not(target_arch = "wasm32"))]
fn find_case_insensitive(base: &Path, rel: &Path) -> Option<PathBuf> {
    let mut cur = base.to_path_buf();
    for comp in rel.components() {
        let name = comp.as_os_str().to_string_lossy();
        let exact = cur.join(name.as_ref());
        if exact.exists() {
            cur = exact;
            continue;
        }
        let lower = name.to_ascii_lowercase();
        let entries = std::fs::read_dir(&cur).ok()?;
        let matched = entries.flatten().find_map(|entry| {
            let ename = entry.file_name().to_string_lossy().into_owned();
            (ename.to_ascii_lowercase() == lower).then(|| entry.path())
        })?;
        cur = matched;
    }
    cur.is_file().then_some(cur)
}

#[cfg(not(target_arch = "wasm32"))]
fn probe_video(path: &Path) -> Option<(u32, u32, f64, f64)> {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height,r_frame_rate,duration:format=duration",
            "-of",
            "default=noprint_wrappers=1",
        ])
        .arg(path)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut width = 0u32;
    let mut height = 0u32;
    let mut fps = 24.0f64;
    let mut duration_sec = 0.0f64;
    for line in text.lines() {
        if let Some((k, v)) = line.split_once('=') {
            match k.trim() {
                "width" => {
                    if let Ok(w) = v.trim().parse::<u32>() {
                        width = w;
                    }
                }
                "height" => {
                    if let Ok(h) = v.trim().parse::<u32>() {
                        height = h;
                    }
                }
                "r_frame_rate" => {
                    if let Some((num, den)) = v.trim().split_once('/') {
                        if let (Ok(n), Ok(d)) = (num.parse::<f64>(), den.parse::<f64>()) {
                            if d > 0.0 && n > 0.0 {
                                fps = (n / d).clamp(1.0, 240.0);
                            }
                        }
                    } else if let Ok(f) = v.trim().parse::<f64>() {
                        if f > 0.0 {
                            fps = f.clamp(1.0, 240.0);
                        }
                    }
                }
                "duration" => {
                    if duration_sec <= 0.0 {
                        if let Ok(d) = v.trim().parse::<f64>() {
                            if d.is_finite() && d > 0.0 {
                                duration_sec = d;
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
    if width == 0 || height == 0 || width > 4096 || height > 4096 {
        return None;
    }
    Some((width, height, fps, duration_sec * 1000.0))
}
