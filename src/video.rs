//! Lightweight Xbox 360 `#![no_std]` video state machine (zero `ffmpeg` / desktop process spawn).

use crate::std::collections::VecDeque;
use crate::std::path::{Path, PathBuf};
use alloc::string::String;

pub(crate) const VIDEO_STATUS_CLOSED: i32 = 0;
pub(crate) const VIDEO_STATUS_PREPARING: i32 = 1;
pub(crate) const VIDEO_STATUS_PLAYING: i32 = 2;
pub(crate) const VIDEO_STATUS_PAUSED: i32 = 3;

#[derive(Default)]
pub(crate) struct VideoState {
    pub status: i32,
    pub path: Option<PathBuf>,
    pub surface_id: i32,
    pub width: u32,
    pub height: u32,
    pub position_ms: f64,
    pub duration_ms: f64,
    pub volume: f64,
    pub looping: bool,
    pub pending_events: VecDeque<&'static str>,
}

impl VideoState {
    pub fn open(&mut self, _root: &Path, _bundle_root: &Path, _raw: &str) -> i32 {
        self.status = VIDEO_STATUS_CLOSED;
        self.pending_events.push_back("video_end");
        -1
    }

    pub fn close(&mut self) -> Option<i32> {
        self.status = VIDEO_STATUS_CLOSED;
        self.path = None;
        self.position_ms = 0.0;
        let old = (self.surface_id >= 0).then_some(self.surface_id);
        self.surface_id = -1;
        old
    }

    pub fn pause(&mut self) {
        if self.status == VIDEO_STATUS_PLAYING {
            self.status = VIDEO_STATUS_PAUSED;
        }
    }

    pub fn resume(&mut self) {
        if self.status == VIDEO_STATUS_PAUSED {
            self.status = VIDEO_STATUS_PLAYING;
        }
    }

    pub fn seek_to(&mut self, ms: f64) {
        self.position_ms = ms.max(0.0);
    }

    pub fn set_volume(&mut self, vol: f64) {
        self.volume = vol.clamp(0.0, 1.0);
    }

    pub fn set_looping(&mut self, on: bool) {
        self.looping = on;
    }

    pub fn draw_status(&self) -> i32 {
        if self.status == VIDEO_STATUS_PLAYING && self.surface_id >= 0 {
            0
        } else {
            -1
        }
    }

    #[allow(dead_code)]
    pub fn status_name(&self) -> String {
        String::from(match self.status {
            VIDEO_STATUS_PREPARING => "preparing",
            VIDEO_STATUS_PLAYING => "playing",
            VIDEO_STATUS_PAUSED => "paused",
            _ => "closed",
        })
    }
}
