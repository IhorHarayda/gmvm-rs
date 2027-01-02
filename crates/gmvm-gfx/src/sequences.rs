//! GameMaker Sequences (`SEQN` chunk parser, runtime sequence assets, and layer sequence playback).

use crate::Result;
use crate::archive::Archive;
use crate::graphics::{Canvas, Color, Graphics, SpriteDraw};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Sequence playback mode (matches GameMaker `seqplay_*` constants).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SequencePlayback {
    #[default]
    OneShot = 0,
    Loop = 1,
    PingPong = 2,
}

impl SequencePlayback {
    pub fn from_i32(v: i32) -> Self {
        match v {
            1 => Self::Loop,
            2 => Self::PingPong,
            _ => Self::OneShot,
        }
    }
}

/// Keyframe for a numeric or sprite track inside a sequence.
#[derive(Clone, Debug)]
pub struct SequenceKeyframe {
    pub frame: f64,
    pub length: f64,
    pub values: Vec<f64>,
    pub asset_id: i32,
}

/// A track within a sequence asset.
#[derive(Clone, Debug)]
pub struct SequenceTrack {
    pub name: Arc<str>,
    pub track_type: i32, // 0=Graphic/Sprite, 1=Audio, 2=Real, 3=Color, 4=Instance, 5=Text, etc.
    pub visible: bool,
    pub sprite_id: i32,
    pub object_id: i32,
    pub position_keys: Vec<SequenceKeyframe>,
    pub scale_keys: Vec<SequenceKeyframe>,
    pub rotation_keys: Vec<SequenceKeyframe>,
    pub color_keys: Vec<SequenceKeyframe>,
    pub image_index_keys: Vec<SequenceKeyframe>,
}

impl Default for SequenceTrack {
    fn default() -> Self {
        Self {
            name: Arc::from(""),
            track_type: 0,
            visible: true,
            sprite_id: -1,
            object_id: -1,
            position_keys: Vec::new(),
            scale_keys: Vec::new(),
            rotation_keys: Vec::new(),
            color_keys: Vec::new(),
            image_index_keys: Vec::new(),
        }
    }
}

/// A sequence asset (either parsed from `SEQN` or created at runtime via `sequence_create`).
#[derive(Clone, Debug)]
pub struct SequenceAsset {
    pub id: i32,
    pub name: Arc<str>,
    pub playback: SequencePlayback,
    pub playback_speed: f64,
    pub playback_speed_type: i32, // 0 = frames per second, 1 = frames per game frame
    pub length: f64,
    pub origin_x: f64,
    pub origin_y: f64,
    pub tracks: Vec<SequenceTrack>,
}

impl Default for SequenceAsset {
    fn default() -> Self {
        Self {
            id: -1,
            name: Arc::from(""),
            playback: SequencePlayback::OneShot,
            playback_speed: 30.0,
            playback_speed_type: 0,
            length: 60.0,
            origin_x: 0.0,
            origin_y: 0.0,
            tracks: Vec::new(),
        }
    }
}

/// A live sequence element placed on a room layer (`layer_sequence_create`).
#[derive(Clone, Debug)]
pub struct LayerSequenceInstance {
    pub element_id: i32,
    pub layer_id: i32,
    pub sequence_id: i32,
    pub x: f64,
    pub y: f64,
    pub xscale: f64,
    pub yscale: f64,
    pub angle: f64,
    pub head_position: f64,
    pub head_direction: i32, // 1 = forward, -1 = backward
    pub speed_scale: f64,
    pub paused: bool,
    pub finished: bool,
    pub length: f64,
    pub object_overrides: BTreeMap<i32, i32>,
}

impl LayerSequenceInstance {
    pub fn new(
        element_id: i32,
        layer_id: i32,
        sequence_id: i32,
        x: f64,
        y: f64,
        length: f64,
    ) -> Self {
        Self {
            element_id,
            layer_id,
            sequence_id,
            x,
            y,
            xscale: 1.0,
            yscale: 1.0,
            angle: 0.0,
            head_position: 0.0,
            head_direction: 1,
            speed_scale: 1.0,
            paused: false,
            finished: false,
            length: length.max(0.0),
            object_overrides: BTreeMap::new(),
        }
    }

    /// Advances the sequence head position by one game step.
    pub fn step(&mut self, asset: Option<&SequenceAsset>, room_speed: f64) {
        if self.paused || self.finished {
            return;
        }
        let (playback, speed, speed_type, len) = match asset {
            Some(a) => (
                a.playback,
                a.playback_speed,
                a.playback_speed_type,
                if a.length > 0.0 {
                    a.length
                } else {
                    self.length
                },
            ),
            None => (SequencePlayback::OneShot, 1.0, 1, self.length),
        };
        if len <= 0.0 {
            self.finished = true;
            return;
        }
        let delta = if speed_type == 0 {
            // Frames per second
            (speed / room_speed.max(1.0)) * self.speed_scale
        } else {
            // Frames per game frame
            speed * self.speed_scale
        };
        self.head_position += delta * f64::from(self.head_direction);

        match playback {
            SequencePlayback::OneShot => {
                if self.head_direction >= 0 && self.head_position >= len {
                    self.head_position = len;
                    self.finished = true;
                } else if self.head_direction < 0 && self.head_position <= 0.0 {
                    self.head_position = 0.0;
                    self.finished = true;
                }
            }
            SequencePlayback::Loop => {
                self.head_position = self.head_position.rem_euclid(len);
            }
            SequencePlayback::PingPong => {
                if self.head_position >= len {
                    self.head_position = (len - (self.head_position - len)).clamp(0.0, len);
                    self.head_direction = -1;
                } else if self.head_position <= 0.0 {
                    self.head_position = (-self.head_position).clamp(0.0, len);
                    self.head_direction = 1;
                }
            }
        }
    }
}

/// Evaluates a linearly interpolated keyframe track at `frame`.
pub fn eval_track_vec(keys: &[SequenceKeyframe], frame: f64, default: &[f64]) -> Vec<f64> {
    if keys.is_empty() {
        return default.to_vec();
    }
    if frame <= keys[0].frame || keys.len() == 1 {
        return if keys[0].values.is_empty() {
            default.to_vec()
        } else {
            keys[0].values.clone()
        };
    }
    for w in keys.windows(2) {
        let (a, b) = (&w[0], &w[1]);
        if frame >= a.frame && frame <= b.frame {
            let span = (b.frame - a.frame).max(1e-9);
            let t = ((frame - a.frame) / span).clamp(0.0, 1.0);
            let n = a.values.len().max(b.values.len()).max(default.len());
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let va = a
                    .values
                    .get(i)
                    .copied()
                    .or_else(|| default.get(i).copied())
                    .unwrap_or(0.0);
                let vb = b
                    .values
                    .get(i)
                    .copied()
                    .or_else(|| default.get(i).copied())
                    .unwrap_or(va);
                out.push(va + (vb - va) * t);
            }
            return out;
        }
    }
    let last = keys.last().unwrap();
    if last.values.is_empty() {
        default.to_vec()
    } else {
        last.values.clone()
    }
}

/// Renders a live sequence instance's visual tracks onto `canvas`.
pub fn draw_sequence_instance(
    inst: &LayerSequenceInstance,
    asset: &SequenceAsset,
    graphics: &Graphics,
    canvas: &mut Canvas,
) {
    let frame = inst.head_position;
    let (sin_p, cos_p) = inst.angle.to_radians().sin_cos();

    for track in &asset.tracks {
        if !track.visible || track.sprite_id < 0 {
            continue;
        }
        let pos = eval_track_vec(&track.position_keys, frame, &[0.0, 0.0]);
        let scl = eval_track_vec(&track.scale_keys, frame, &[1.0, 1.0]);
        let rot = eval_track_vec(&track.rotation_keys, frame, &[0.0]);
        let col = eval_track_vec(&track.color_keys, frame, &[1.0, 1.0, 1.0, 1.0]);
        let img = eval_track_vec(&track.image_index_keys, frame, &[0.0]);

        let lx = (pos.first().copied().unwrap_or(0.0) - asset.origin_x) * inst.xscale;
        let ly = (pos.get(1).copied().unwrap_or(0.0) - asset.origin_y) * inst.yscale;
        let wx = inst.x + lx * cos_p + ly * sin_p;
        let wy = inst.y - lx * sin_p + ly * cos_p;

        let r = (col.first().copied().unwrap_or(1.0).clamp(0.0, 1.0) * 255.0).round() as u8;
        let g = (col.get(1).copied().unwrap_or(1.0).clamp(0.0, 1.0) * 255.0).round() as u8;
        let b = (col.get(2).copied().unwrap_or(1.0).clamp(0.0, 1.0) * 255.0).round() as u8;
        let a = col.get(3).copied().unwrap_or(1.0).clamp(0.0, 1.0);
        let bgr = u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16);

        let draw = SpriteDraw {
            id: track.sprite_id,
            frame: img.first().copied().unwrap_or(0.0),
            position: [wx, wy],
            scale: [
                scl.first().copied().unwrap_or(1.0) * inst.xscale,
                scl.get(1).copied().unwrap_or(1.0) * inst.yscale,
            ],
            angle: inst.angle + rot.first().copied().unwrap_or(0.0),
            blend: Color(bgr),
            alpha: a,
            gradient: None,
        };
        let _ = graphics.draw_shaded(canvas, &draw, None);
    }
}

/// Parses the `SEQN` chunk from a GameMaker `data.win` archive (best-effort, version-tolerant).
pub fn read_sequences(archive: &Archive<'_>) -> Result<Vec<SequenceAsset>> {
    if archive.range(b"SEQN").is_none() {
        return Ok(Vec::new());
    }
    let pointers = match archive.list(b"SEQN") {
        Ok(list) => list,
        Err(_) => return Ok(Vec::new()),
    };
    let mut sequences = Vec::with_capacity(pointers.len());
    for (id, pointer) in pointers.into_iter().enumerate() {
        let Ok(mut reader) = archive.at(b"SEQN", pointer) else {
            continue;
        };
        let Ok(name_ptr) = reader.pointer() else {
            continue;
        };
        let name = archive
            .string(name_ptr)
            .unwrap_or_else(|_| Arc::from(format!("seq_{id}")));
        let playback = SequencePlayback::from_i32(reader.int().unwrap_or(0));
        let playback_speed = reader.single().unwrap_or(30.0);
        let playback_speed_type = reader.int().unwrap_or(0);
        let length = reader.single().unwrap_or(60.0);
        let origin_x = f64::from(reader.int().unwrap_or(0));
        let origin_y = f64::from(reader.int().unwrap_or(0));
        sequences.push(SequenceAsset {
            id: id as i32,
            name,
            playback,
            playback_speed,
            playback_speed_type,
            length,
            origin_x,
            origin_y,
            tracks: Vec::new(),
        });
    }
    Ok(sequences)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sequence_playback_modes_advance_properly() {
        let mut asset = SequenceAsset {
            id: 0,
            name: Arc::from("seq_test"),
            playback: SequencePlayback::Loop,
            playback_speed: 30.0,
            playback_speed_type: 0,
            length: 10.0,
            ..Default::default()
        };
        let mut inst = LayerSequenceInstance::new(100, 1, 0, 10.0, 20.0, 10.0);
        for _ in 0..12 {
            inst.step(Some(&asset), 30.0);
        }
        assert!(!inst.finished);
        assert!((inst.head_position - 2.0).abs() < 1e-6);

        // OneShot finishes at length.
        asset.playback = SequencePlayback::OneShot;
        inst.head_position = 9.0;
        inst.step(Some(&asset), 30.0);
        assert!(inst.finished);
        assert!((inst.head_position - 10.0).abs() < 1e-6);

        // PingPong reverses direction at length.
        asset.playback = SequencePlayback::PingPong;
        inst.finished = false;
        inst.head_position = 9.5;
        inst.head_direction = 1;
        inst.step(Some(&asset), 30.0);
        assert_eq!(inst.head_direction, -1);
        assert!((inst.head_position - 9.5).abs() < 1e-6);
    }

    #[test]
    fn keyframe_interpolation_is_linear() {
        let keys = vec![
            SequenceKeyframe {
                frame: 0.0,
                length: 10.0,
                values: vec![0.0, 100.0],
                asset_id: -1,
            },
            SequenceKeyframe {
                frame: 10.0,
                length: 1.0,
                values: vec![100.0, 0.0],
                asset_id: -1,
            },
        ];
        let mid = eval_track_vec(&keys, 5.0, &[0.0, 0.0]);
        assert!((mid[0] - 50.0).abs() < 1e-6);
        assert!((mid[1] - 50.0).abs() < 1e-6);
    }
}
