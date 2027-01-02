use crate::crypto::{b64_decode, b64_encode, crc32_ieee, md5_hex, sha1_hex, wildcard_match};
pub(crate) use crate::ds::DataStructures;
use crate::ds::{
    DataStructure, DsList, DsMap, DsNested, MpGrid, deserialize_ds_grid, deserialize_ds_list,
    deserialize_ds_map, serialize_ds_grid, serialize_ds_list, serialize_ds_map, value_to_json,
};
use crate::game::{CollisionShape, overlaps};
use crate::graphics::{Color, Gradient};
use crate::program::InstField;
use crate::render_state::{
    Camera, Fog, IDENTITY_MATRIX, ParticleColorMode, ParticleEmitter, ParticleSystem, ParticleType,
    PrimitiveBuilder, PrimitiveVertex, TextureRef, default_sprite_draw,
};
use crate::room_layers::{Backdrop, Layer, LayerData, LayerSprite, TileMap};
use crate::value::{Callable, FxHashMap, StructData, Variables};
use crate::vm::{ARRAY_LIMIT, Context, Receiver, TimeSource, array_get, array_index, array_set};
use crate::{Error, Result, Value, Vm};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

mod collections_ext;
mod core_math_str;
mod draw_geom;
mod draw_render;
mod gameplay_ext;
mod helpers;
#[cfg(test)]
mod tests;
mod world_io;

pub(crate) use helpers::{Random, now_datetime_parts};

impl Vm {
    pub(crate) fn call_builtin(
        &mut self,
        name: &str,
        context: &Context,
        args: Vec<Value>,
        depth: usize,
    ) -> Result<Value> {
        if let Some(res) = self.call_core_math_str(name, context, &args, depth)? {
            return Ok(res);
        }
        if let Some(res) = self.call_world_io(name, context, &args, depth)? {
            return Ok(res);
        }
        if let Some(res) = self.call_draw_render(name, context, &args, depth)? {
            return Ok(res);
        }
        if let Some(res) = self.call_draw_geom(name, context, &args, depth)? {
            return Ok(res);
        }
        if let Some(res) = self.call_collections_ext(name, context, &args, depth)? {
            return Ok(res);
        }
        if let Some(res) = self.call_gameplay_ext(name, context, &args, depth)? {
            return Ok(res);
        }
        use Value::{Bool, Int, Text};
        let ret = match name {
            name if name.starts_with("steam_") => Bool(false),
            _ => {
                if self.strict_builtins {
                    return Err(Error::new(format!(
                        "unsupported built-in {name} ({} arguments)",
                        args.len()
                    )));
                }
                let key: Arc<str> = Arc::from(name);
                if self.warned_unknown_builtins.insert(key) {
                    eprintln!(
                        "gmvm: ignoring unknown built-in `{name}` ({} args)",
                        args.len()
                    );
                }
                if name.contains("_is_")
                    || name.contains("_has_")
                    || name.contains("_exists")
                    || name.contains("_enabled")
                    || name.contains("_supported")
                {
                    Bool(false)
                } else if name.contains("_get_name") || name.contains("_get_string") {
                    Text(Arc::from(""))
                } else {
                    Int(0)
                }
            }
        };
        Ok(ret)
    }

    pub(super) fn sync_active_canvas_matrices(&mut self) {
        let world_m = self.world.render.matrices[2];
        let view_m = self.world.render.matrices[0];
        let proj_m = self.world.render.matrices[1];
        let has_custom = self.world.render.d3d_enabled
            || world_m != IDENTITY_MATRIX
            || view_m != IDENTITY_MATRIX
            || proj_m != IDENTITY_MATRIX;
        if let Some(canvas) = self.world.canvas.as_mut() {
            let (w, h) = canvas.dimensions();
            if has_custom {
                let effective_proj = if proj_m != IDENTITY_MATRIX {
                    proj_m
                } else {
                    let wf = f64::from(w.max(1));
                    let hf = f64::from(h.max(1));
                    [
                        2.0 / wf,
                        0.0,
                        0.0,
                        0.0,
                        0.0,
                        -2.0 / hf,
                        0.0,
                        0.0,
                        0.0,
                        0.0,
                        1.0 / 32000.0,
                        0.0,
                        -1.0,
                        1.0,
                        0.5,
                        1.0,
                    ]
                };
                canvas.set_matrices_3d(
                    world_m,
                    view_m,
                    effective_proj,
                    [0.0, 0.0, f64::from(w), f64::from(h)],
                );
            } else {
                canvas.clear_matrices_3d();
            }
        }
    }

    pub(super) fn merge_sort_gml(
        &mut self,
        slice: &mut [Value],
        func: &Value,
        context: &Context,
        depth: usize,
    ) -> Result<()> {
        let len = slice.len();
        if len <= 1 {
            return Ok(());
        }
        let mid = len / 2;
        self.merge_sort_gml(&mut slice[..mid], func, context, depth)?;
        self.merge_sort_gml(&mut slice[mid..], func, context, depth)?;
        let mut merged = Vec::with_capacity(len);
        let (mut i, mut j) = (0, mid);
        while i < mid && j < len {
            let cmp = self
                .call_value(
                    func.clone(),
                    context.this.value(),
                    context,
                    vec![slice[i].clone(), slice[j].clone()],
                    depth,
                )?
                .real();
            if cmp <= 0.0 {
                merged.push(slice[i].clone());
                i += 1;
            } else {
                merged.push(slice[j].clone());
                j += 1;
            }
        }
        merged.extend_from_slice(&slice[i..mid]);
        merged.extend_from_slice(&slice[j..len]);
        slice.clone_from_slice(&merged);
        Ok(())
    }

    pub(super) fn json_value(&mut self, value: serde_json::Value, legacy: bool) -> Result<Value> {
        use serde_json::Value as Json;
        Ok(match value {
            Json::Null => Value::Undefined,
            Json::Bool(value) => Value::Bool(value),
            Json::Number(number) => Value::Real(number.as_f64().unwrap_or_default()),
            Json::String(text) => Value::Text(Arc::from(text)),
            Json::Array(items) => {
                let mut out = Vec::with_capacity(items.len());
                let mut nested = FxHashMap::default();
                for (idx, item) in items.into_iter().enumerate() {
                    if legacy {
                        match &item {
                            Json::Array(_) => {
                                nested.insert(idx, DsNested::List);
                            }
                            Json::Object(_) => {
                                nested.insert(idx, DsNested::Map);
                            }
                            _ => {}
                        }
                    }
                    out.push(self.json_value(item, legacy)?);
                }
                if legacy {
                    Value::Int(
                        self.data
                            .create(DataStructure::List(DsList::from_items(out, nested)))?,
                    )
                } else {
                    Value::array(out)
                }
            }
            Json::Object(items) => {
                if legacy {
                    let mut map = DsMap::default();
                    for (key, item) in items {
                        let nested = match &item {
                            Json::Array(_) => DsNested::List,
                            Json::Object(_) => DsNested::Map,
                            _ => DsNested::None,
                        };
                        let val = self.json_value(item, true)?;
                        map.set_nested(Value::Text(Arc::from(key)), val, nested);
                    }
                    Value::Int(self.data.create(DataStructure::Map(map))?)
                } else {
                    let mut fields = Variables::default();
                    fields.reserve(items.len());
                    for (key, item) in items {
                        let val = self.json_value(item, false)?;
                        fields.insert(Arc::from(key), val);
                    }
                    Value::object(fields)
                }
            }
        })
    }
}
