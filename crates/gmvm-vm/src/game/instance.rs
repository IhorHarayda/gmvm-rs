use super::*;

pub(crate) struct Instance {
    pub object: i32,
    pub x: f64,
    pub y: f64,
    pub xstart: f64,
    pub ystart: f64,
    pub xprevious: f64,
    pub yprevious: f64,
    pub hspeed: f64,
    pub vspeed: f64,
    pub speed: f64,
    pub direction: f64,
    pub friction: f64,
    pub gravity: f64,
    pub gravity_direction: f64,
    pub sprite_index: i32,
    pub mask_index: i32,
    pub image_index: f64,
    pub image_speed: f64,
    pub image_xscale: f64,
    pub image_yscale: f64,
    pub image_angle: f64,
    pub image_alpha: f64,
    pub image_blend: u32,
    pub depth: f64,
    pub depth_order: u64,
    pub layer: i32,
    pub visible: bool,
    pub solid: bool,
    pub persistent: bool,
    pub path_index: i32,
    pub path_position: f64,
    pub path_positionprevious: f64,
    pub path_speed: f64,
    pub path_scale: f64,
    pub path_orientation: f64,
    pub path_endaction: i32,
    pub path_origin: [f64; 2],
    pub path_anchor: [f64; 2],
    pub timeline_index: i32,
    pub timeline_position: f64,
    pub timeline_speed: f64,
    pub timeline_running: bool,
    pub timeline_loop: bool,
    pub alarm: [i32; 12],
    pub alarm_array: Option<Array>,
    pub vars: Variables,
}

impl Instance {
    pub fn ensure_alarm_array(&mut self) -> Array {
        if let Some(arr) = &self.alarm_array {
            return arr.clone();
        }
        let arr = std::rc::Rc::new(std::cell::RefCell::new(
            self.alarm.iter().map(|&v| Value::Int(v)).collect(),
        ));
        self.alarm_array = Some(arr.clone());
        arr
    }

    #[inline]
    pub fn get_alarm(&self, index: usize) -> i32 {
        if let Some(arr) = &self.alarm_array {
            arr.borrow().get(index).map(Value::id).unwrap_or(-1)
        } else {
            self.alarm.get(index).copied().unwrap_or(-1)
        }
    }

    #[inline]
    pub fn set_alarm(&mut self, index: usize, value: i32) {
        if let Some(arr) = &self.alarm_array {
            let mut arr = arr.borrow_mut();
            if index >= arr.len() {
                arr.resize(index + 1, Value::Int(-1));
            }
            arr[index] = Value::Int(value);
        } else if index < 12 {
            self.alarm[index] = value;
        } else {
            let arr = self.ensure_alarm_array();
            let mut arr = arr.borrow_mut();
            arr.resize(index + 1, Value::Int(-1));
            arr[index] = Value::Int(value);
        }
    }

    pub fn clone_for_copy(&self) -> Self {
        let alarm = if let Some(arr) = &self.alarm_array {
            let borrowed = arr.borrow();
            std::array::from_fn(|i| borrowed.get(i).map(Value::id).unwrap_or(-1))
        } else {
            self.alarm
        };
        Self {
            object: self.object,
            x: self.x,
            y: self.y,
            xstart: self.xstart,
            ystart: self.ystart,
            xprevious: self.xprevious,
            yprevious: self.yprevious,
            hspeed: self.hspeed,
            vspeed: self.vspeed,
            speed: self.speed,
            direction: self.direction,
            friction: self.friction,
            gravity: self.gravity,
            gravity_direction: self.gravity_direction,
            sprite_index: self.sprite_index,
            mask_index: self.mask_index,
            image_index: self.image_index,
            image_speed: self.image_speed,
            image_xscale: self.image_xscale,
            image_yscale: self.image_yscale,
            image_angle: self.image_angle,
            image_alpha: self.image_alpha,
            image_blend: self.image_blend,
            depth: self.depth,
            depth_order: self.depth_order,
            layer: self.layer,
            visible: self.visible,
            solid: self.solid,
            persistent: self.persistent,
            path_index: self.path_index,
            path_position: self.path_position,
            path_positionprevious: self.path_positionprevious,
            path_speed: self.path_speed,
            path_scale: self.path_scale,
            path_orientation: self.path_orientation,
            path_endaction: self.path_endaction,
            path_origin: self.path_origin,
            path_anchor: self.path_anchor,
            timeline_index: self.timeline_index,
            timeline_position: self.timeline_position,
            timeline_speed: self.timeline_speed,
            timeline_running: self.timeline_running,
            timeline_loop: self.timeline_loop,
            alarm,
            alarm_array: None,
            vars: self.vars.clone(),
        }
    }
}
