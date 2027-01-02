use crate::archive::Archive;
use crate::graphics::{Canvas, Color, Graphics, SpriteDraw};
use crate::program::{BuiltinVar, GameInfo, InstField};
use crate::raster::Projection;
use crate::render_state::{Camera, PrimitiveVertex, RenderState, TextureRef, default_sprite_draw};
use crate::room_layers::{ELEMENT_ID_BASE, Layer, LayerData};
use crate::value::{Array, FxHashMap, FxHashSet, Variables};
use crate::vm::{Context, INSTANCE_BASE, Receiver};
use crate::{Error, Program, Result, Value, Vm};
use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

mod assets;
mod collision;
mod input;
mod instance;
#[cfg(test)]
mod tests;
mod vm_runtime;
mod world;

pub use assets::{AnimCurve, AnimCurveChannel, AnimCurvePoint, GameAssets, PathAsset};
pub(crate) use collision::{CollisionShape, overlaps};
pub(crate) use input::Input;
pub(crate) use instance::Instance;
use world::make_audio_bus_struct;
pub(crate) use world::make_audio_effect_struct;

const MAX_INSTANCES: usize = 100_000;

pub type ResolvedEventMap = FxHashMap<(u32, u32), (usize, Arc<[usize]>)>;

#[derive(Debug)]
pub struct Object {
    pub name: Arc<str>,
    pub sprite: i32,
    pub mask: i32,
    pub depth: i32,
    pub parent: i32,
    pub visible: bool,
    pub solid: bool,
    pub persistent: bool,
    pub events: FxHashMap<(u32, u32), Vec<usize>>,
    pub ancestors: Vec<i32>,
    pub resolved_events: ResolvedEventMap,
    pub collision_targets: Vec<u32>,
    pub has_draw_event: bool,
}

#[derive(Clone, Copy)]
pub struct Placement {
    pub obj: i32,
    pub id: i32,
    pub position: [f64; 2],
    pub scale: [f64; 2],
    pub rotation: f64,
    pub color: u32,
    pub image_index: f64,
    pub image_speed: f64,
    pub pre_create: Option<usize>,
    pub creation: Option<usize>,
    pub depth: Option<i32>,
    pub layer: Option<i32>,
}

#[derive(Clone, Copy, Default)]
pub struct View {
    pub visible: bool,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub port_x: i32,
    pub port_y: i32,
    pub port_width: i32,
    pub port_height: i32,
    pub border: [i32; 2],
    pub speed: [i32; 2],
    pub target: i32,
}

pub(super) struct ActiveView {
    index: usize,
    rect: [f64; 4],
    port: [f64; 4],
    angle: f64,
}

#[derive(Clone)]
pub struct Room {
    pub name: Arc<str>,
    pub width: u32,
    pub height: u32,
    pub speed: u32,
    pub color: Color,
    pub clear: bool,
    pub preserve_display: bool,
    pub persistent: bool,
    pub creation: Option<usize>,
    pub placements: Vec<Placement>,
    pub layers: Vec<Layer>,
    pub views_enabled: bool,
    pub views: Vec<View>,
}

pub(super) struct GameChange {
    archive: PathBuf,
    parameters: Vec<String>,
}

pub(crate) struct SavedRoomState {
    pub instances: Vec<(i32, Instance, bool)>,
    pub layers: Vec<Layer>,
    pub view_cameras: Vec<(usize, Camera)>,
    pub view_vars: Vec<(&'static str, Value)>,
}

pub(crate) struct World {
    pub assets: GameAssets,
    pub instances: FxHashMap<i32, Instance>,
    pub order: Vec<i32>,
    pub active_count: usize,
    pub object_counts: Vec<u32>,
    pub ancestor_counts: Vec<u32>,
    pub object_instances: Vec<Vec<i32>>,
    next_id: i32,
    next_depth_order: u64,
    pub room: i32,
    pub layers: Vec<Layer>,
    pub next_element_id: i32,
    pub target_room: i32,
    pub next_room: Option<i32>,
    pub restart_requested: bool,
    pub ended: bool,
    pub ticks: u64,
    pub fps: f64,
    pub delta_time_us: Option<f64>,
    pub input: Input,
    pub pads: crate::gamepad::Gamepads,
    pub launch_args: Vec<String>,
    pub variables: Variables,
    pub canvas: Option<Canvas>,
    pub presented: Option<Canvas>,
    drawing_to_window: bool,
    pub render: RenderState,
    pub audio: crate::audio::Audio,
    pub color: Color,
    pub text_style: crate::fonts::TextStyle,
    pub alpha: f64,
    pub circle_precision: i32,
    pub gui_size: Option<[i32; 2]>,
    pub gui_transform: [f64; 4],
    pub root: PathBuf,
    pub bundle_root: PathBuf,
    pub save_root: PathBuf,
    pub save_root_explicit: bool,
    pub target_os: i32,
    pub score: f64,
    pub lives: f64,
    pub health: f64,
    pub async_load: i32,
    destroying: FxHashSet<i32>,
    pub pending_destroy: FxHashSet<i32>,
    pub destroyed_instances: FxHashSet<i32>,
    pub deactivated: FxHashSet<i32>,
    pub method_bound_instances: FxHashSet<i32>,
    pub detached_instances: FxHashMap<i32, crate::value::Struct>,
    pub persistent_rooms: FxHashMap<i32, SavedRoomState>,
    pending_game: Option<GameChange>,
    pub runtime_sequences: std::collections::BTreeMap<i32, crate::sequences::SequenceAsset>,
    pub next_sequence_id: i32,
    pub layer_sequences: std::collections::BTreeMap<i32, crate::sequences::LayerSequenceInstance>,
    pub next_sequence_elem: i32,
    pub audio_buses: std::collections::BTreeMap<i32, Value>,
    pub next_audio_bus: i32,
    pub game_generation: u64,
    #[cfg(feature = "gpu")]
    pub gpu_shader_exec: Option<crate::gpu::GpuShaderExecutor>,
    #[cfg(feature = "gpu")]
    pub gpu_shader_init_attempted: bool,
    #[cfg(feature = "gpu")]
    pub force_gpu_shaders: bool,
}

impl Default for World {
    fn default() -> Self {
        Self {
            assets: GameAssets::default(),
            instances: FxHashMap::default(),
            order: Vec::new(),
            active_count: 0,
            object_counts: Vec::new(),
            ancestor_counts: Vec::new(),
            object_instances: Vec::new(),
            next_id: INSTANCE_BASE,
            next_depth_order: 0,
            room: -1,
            layers: Vec::new(),
            next_element_id: ELEMENT_ID_BASE + 100_000,
            target_room: -1,
            next_room: None,
            restart_requested: false,
            ended: false,
            ticks: 0,
            fps: 60.0,
            delta_time_us: None,
            input: Input::default(),
            pads: Default::default(),
            launch_args: Vec::new(),
            variables: FxHashMap::default(),
            canvas: None,
            presented: None,
            drawing_to_window: false,
            color: Color::WHITE,
            alpha: 1.0,
            circle_precision: 24,
            text_style: Default::default(),
            audio: Default::default(),
            render: RenderState::new(),
            gui_size: None,
            gui_transform: [1.0, 1.0, 0.0, 0.0],
            root: PathBuf::from("."),
            bundle_root: PathBuf::from("."),
            save_root: PathBuf::from("."),
            save_root_explicit: false,
            target_os: 0,
            score: 0.0,
            lives: -1.0,
            health: 100.0,
            async_load: -1,
            destroying: FxHashSet::default(),
            pending_destroy: FxHashSet::default(),
            destroyed_instances: FxHashSet::default(),
            deactivated: FxHashSet::default(),
            method_bound_instances: FxHashSet::default(),
            detached_instances: FxHashMap::default(),
            persistent_rooms: FxHashMap::default(),
            pending_game: None,
            runtime_sequences: std::collections::BTreeMap::new(),
            next_sequence_id: 100_000,
            layer_sequences: std::collections::BTreeMap::new(),
            next_sequence_elem: crate::room_layers::ELEMENT_ID_BASE + 500_000,
            audio_buses: {
                let mut map = std::collections::BTreeMap::new();
                map.insert(0, make_audio_bus_struct(0));
                map
            },
            next_audio_bus: 1,
            game_generation: 0,
            #[cfg(feature = "gpu")]
            gpu_shader_exec: None,
            #[cfg(feature = "gpu")]
            gpu_shader_init_attempted: false,
            #[cfg(feature = "gpu")]
            force_gpu_shaders: false,
        }
    }
}
