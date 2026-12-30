#[cfg(target_os = "none")]
#[allow(unused_imports)]
use crate::{float_ext::FloatMath as _, std};
#[cfg(target_os = "none")]
#[allow(unused_imports)]
use alloc::{borrow::ToOwned, boxed::Box, format, string::{String, ToString}, vec, vec::Vec};
use crate::crypto::{hex_decode, hex_upper};
use crate::value::{FxHashMap, FxHashSet};
use crate::{Error, Result, Value};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum DsNested {
    #[default]
    None,
    List,
    Map,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum DsMapKey {
    Int(i64),
    Float(u64),
    Text(Arc<str>),
    Builtin(Arc<str>),
    Undefined,
    Other(usize),
}

impl DsMapKey {
    #[inline]
    fn from_value(v: &Value) -> Self {
        match v {
            Value::Int(i) => Self::Int(i64::from(*i)),
            Value::Long(l) => Self::Int(*l),
            Value::Bool(b) => Self::Int(i64::from(*b)),
            Value::Asset(a) => Self::Int(i64::from(a & 0x00ff_ffff)),
            Value::Real(r) => {
                if r.is_finite() && r.fract() == 0.0 {
                    let i = *r as i64;
                    if (i as f64) == *r {
                        return Self::Int(i);
                    }
                }
                if r.is_nan() {
                    Self::Float(f64::NAN.to_bits())
                } else if *r == 0.0 {
                    Self::Int(0)
                } else {
                    Self::Float(r.to_bits())
                }
            }
            Value::Text(s) => Self::Text(s.clone()),
            Value::Builtin(name) => Self::Builtin(name.clone()),
            Value::Undefined => Self::Undefined,
            Value::Array(a) => Self::Other(Rc::as_ptr(a) as usize),
            Value::Struct(s) => Self::Other(Rc::as_ptr(s) as usize),
            Value::Function(f) => Self::Other((*f).wrapping_mul(2).wrapping_add(1)),
            Value::Method(m) => Self::Other(Rc::as_ptr(m) as usize),
        }
    }
}

#[derive(Clone)]
struct DsMapSlot {
    key: Value,
    value: Value,
    nested: DsNested,
    prev: Option<usize>,
    next: Option<usize>,
    occupied: bool,
}

/// Insertion-order-preserving O(1) hash map for GameMaker `ds_map`.
#[derive(Clone, Default)]
pub(crate) struct DsMap {
    slots: Vec<DsMapSlot>,
    free: Vec<usize>,
    head: Option<usize>,
    tail: Option<usize>,
    len: usize,
    index: FxHashMap<DsMapKey, usize>,
}

impl DsMap {
    pub fn from_pairs(pairs: impl IntoIterator<Item = (Value, Value, DsNested)>) -> Self {
        let mut map = Self::default();
        for (k, v, nested) in pairs {
            map.set_nested(k, v, nested);
        }
        map
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn clear(&mut self) {
        self.slots.clear();
        self.free.clear();
        self.index.clear();
        self.head = None;
        self.tail = None;
        self.len = 0;
    }

    #[inline]
    pub fn contains(&self, key: &Value) -> bool {
        self.index.contains_key(&DsMapKey::from_value(key))
    }

    #[inline]
    pub fn get(&self, key: &Value) -> Option<&Value> {
        let &slot = self.index.get(&DsMapKey::from_value(key))?;
        Some(&self.slots[slot].value)
    }

    #[inline]
    pub fn get_nested(&self, key: &Value) -> DsNested {
        self.index
            .get(&DsMapKey::from_value(key))
            .map(|&slot| self.slots[slot].nested)
            .unwrap_or(DsNested::None)
    }

    pub fn set_nested(&mut self, key: Value, value: Value, nested: DsNested) -> Option<Value> {
        let hashed = DsMapKey::from_value(&key);
        if let Some(&slot_idx) = self.index.get(&hashed) {
            let slot = &mut self.slots[slot_idx];
            slot.nested = nested;
            return Some(std::mem::replace(&mut slot.value, value));
        }
        let slot_idx = if let Some(free_idx) = self.free.pop() {
            let slot = &mut self.slots[free_idx];
            slot.key = key;
            slot.value = value;
            slot.nested = nested;
            slot.prev = self.tail;
            slot.next = None;
            slot.occupied = true;
            free_idx
        } else {
            let idx = self.slots.len();
            self.slots.push(DsMapSlot {
                key,
                value,
                nested,
                prev: self.tail,
                next: None,
                occupied: true,
            });
            idx
        };
        if let Some(tail) = self.tail {
            self.slots[tail].next = Some(slot_idx);
        } else {
            self.head = Some(slot_idx);
        }
        self.tail = Some(slot_idx);
        self.len += 1;
        self.index.insert(hashed, slot_idx);
        None
    }

    #[inline]
    pub fn set(&mut self, key: Value, value: Value) -> Option<Value> {
        self.set_nested(key, value, DsNested::None)
    }

    pub fn add_nested(&mut self, key: Value, value: Value, nested: DsNested) -> bool {
        let hashed = DsMapKey::from_value(&key);
        if self.index.contains_key(&hashed) {
            return false;
        }
        self.set_nested(key, value, nested);
        true
    }

    pub fn delete(&mut self, key: &Value) -> Option<(Value, DsNested)> {
        let hashed = DsMapKey::from_value(key);
        let slot_idx = self.index.remove(&hashed)?;
        let prev = self.slots[slot_idx].prev;
        let next = self.slots[slot_idx].next;
        if let Some(p) = prev {
            self.slots[p].next = next;
        } else {
            self.head = next;
        }
        if let Some(n) = next {
            self.slots[n].prev = prev;
        } else {
            self.tail = prev;
        }
        let slot = &mut self.slots[slot_idx];
        slot.occupied = false;
        slot.prev = None;
        slot.next = None;
        let old_val = std::mem::take(&mut slot.value);
        let old_nested = std::mem::replace(&mut slot.nested, DsNested::None);
        slot.key = Value::Undefined;
        self.free.push(slot_idx);
        self.len -= 1;
        Some((old_val, old_nested))
    }

    #[inline]
    pub fn first_key(&self) -> Option<Value> {
        self.head.map(|i| self.slots[i].key.clone())
    }

    #[inline]
    pub fn last_key(&self) -> Option<Value> {
        self.tail.map(|i| self.slots[i].key.clone())
    }

    #[inline]
    pub fn next_key(&self, key: &Value) -> Option<Value> {
        let &slot = self.index.get(&DsMapKey::from_value(key))?;
        self.slots[slot].next.map(|n| self.slots[n].key.clone())
    }

    #[inline]
    pub fn prev_key(&self, key: &Value) -> Option<Value> {
        let &slot = self.index.get(&DsMapKey::from_value(key))?;
        self.slots[slot].prev.map(|p| self.slots[p].key.clone())
    }

    pub fn iter(&self) -> DsMapIter<'_> {
        DsMapIter {
            slots: &self.slots,
            cursor: self.head,
        }
    }
}

pub(crate) struct DsMapIter<'a> {
    slots: &'a [DsMapSlot],
    cursor: Option<usize>,
}

impl<'a> Iterator for DsMapIter<'a> {
    type Item = (&'a Value, &'a Value, DsNested);

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        let idx = self.cursor?;
        let slot = &self.slots[idx];
        self.cursor = slot.next;
        Some((&slot.key, &slot.value, slot.nested))
    }
}

#[derive(Clone, Default)]
pub(crate) struct DsList {
    pub items: Vec<Value>,
    pub nested: FxHashMap<usize, DsNested>,
}

impl DsList {
    pub fn from_items(items: Vec<Value>, nested: FxHashMap<usize, DsNested>) -> Self {
        Self { items, nested }
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.nested.clear();
    }

    pub fn mark_nested(&mut self, index: usize, kind: DsNested) {
        if index < self.items.len() {
            if kind == DsNested::None {
                self.nested.remove(&index);
            } else {
                self.nested.insert(index, kind);
            }
        }
    }

    #[inline]
    pub fn get_nested(&self, index: usize) -> DsNested {
        self.nested.get(&index).copied().unwrap_or(DsNested::None)
    }

    pub fn insert_at(&mut self, index: usize, value: Value) {
        self.items.insert(index, value);
        if !self.nested.is_empty() {
            let shifted: FxHashMap<usize, DsNested> = self
                .nested
                .drain()
                .map(|(k, v)| (if k >= index { k + 1 } else { k }, v))
                .collect();
            self.nested = shifted;
        }
    }

    pub fn remove_at(&mut self, index: usize) {
        self.items.remove(index);
        if !self.nested.is_empty() {
            let shifted: FxHashMap<usize, DsNested> = self
                .nested
                .drain()
                .filter_map(|(k, v)| {
                    if k == index {
                        None
                    } else if k > index {
                        Some((k - 1, v))
                    } else {
                        Some((k, v))
                    }
                })
                .collect();
            self.nested = shifted;
        }
    }
}

#[derive(Clone)]
pub(crate) struct MpGrid {
    pub left: f64,
    pub top: f64,
    pub hcells: usize,
    pub vcells: usize,
    pub cellwidth: f64,
    pub cellheight: f64,
    pub cells: Vec<u8>,
}

impl MpGrid {
    pub fn new(
        left: f64,
        top: f64,
        hcells: usize,
        vcells: usize,
        cellwidth: f64,
        cellheight: f64,
    ) -> Result<Self> {
        let total = hcells
            .checked_mul(vcells)
            .filter(|&n| n <= crate::vm::ARRAY_LIMIT)
            .ok_or_else(|| Error::new("mp_grid too large"))?;
        Ok(Self {
            left,
            top,
            hcells,
            vcells,
            cellwidth: cellwidth.max(1.0),
            cellheight: cellheight.max(1.0),
            cells: vec![0; total],
        })
    }

    #[inline]
    pub fn set_cell(&mut self, x: i32, y: i32, val: u8) {
        if x >= 0 && y >= 0 && (x as usize) < self.hcells && (y as usize) < self.vcells {
            self.cells[y as usize * self.hcells + x as usize] = val;
        }
    }

    #[inline]
    pub fn get_cell(&self, x: i32, y: i32) -> i32 {
        if x >= 0 && y >= 0 && (x as usize) < self.hcells && (y as usize) < self.vcells {
            if self.cells[y as usize * self.hcells + x as usize] != 0 {
                -1
            } else {
                0
            }
        } else {
            -1
        }
    }

    pub fn set_rectangle(&mut self, left: f64, top: f64, right: f64, bottom: f64, val: u8) {
        if self.hcells == 0 || self.vcells == 0 {
            return;
        }
        let x0 = ((left.min(right) - self.left) / self.cellwidth).floor() as i32;
        let x1 = ((left.max(right) - self.left) / self.cellwidth).floor() as i32;
        let y0 = ((top.min(bottom) - self.top) / self.cellheight).floor() as i32;
        let y1 = ((top.max(bottom) - self.top) / self.cellheight).floor() as i32;
        let x0 = x0.max(0) as usize;
        let y0 = y0.max(0) as usize;
        let x1 = (x1.min(self.hcells as i32 - 1)).max(-1);
        let y1 = (y1.min(self.vcells as i32 - 1)).max(-1);
        if x1 < 0 || y1 < 0 {
            return;
        }
        for y in y0..=(y1 as usize) {
            for x in x0..=(x1 as usize) {
                self.cells[y * self.hcells + x] = val;
            }
        }
    }

    /// A* grid pathfinding returning world-space waypoints `(x, y)` from start to goal.
    pub fn find_path(
        &self,
        xstart: f64,
        ystart: f64,
        xgoal: f64,
        ygoal: f64,
        allowdiag: bool,
    ) -> Option<Vec<[f64; 2]>> {
        if self.hcells == 0 || self.vcells == 0 {
            return None;
        }
        let sx = ((xstart - self.left) / self.cellwidth).floor() as i32;
        let sy = ((ystart - self.top) / self.cellheight).floor() as i32;
        let gx = ((xgoal - self.left) / self.cellwidth).floor() as i32;
        let gy = ((ygoal - self.top) / self.cellheight).floor() as i32;
        if sx < 0
            || sy < 0
            || gx < 0
            || gy < 0
            || sx as usize >= self.hcells
            || sy as usize >= self.vcells
            || gx as usize >= self.hcells
            || gy as usize >= self.vcells
        {
            return None;
        }
        let (sx, sy, gx, gy) = (sx as usize, sy as usize, gx as usize, gy as usize);
        let start = sy * self.hcells + sx;
        let goal = gy * self.hcells + gx;
        if self.cells[goal] != 0 {
            return None;
        }
        if start == goal {
            return Some(vec![[xstart, ystart], [xgoal, ygoal]]);
        }
        let n = self.hcells * self.vcells;
        let mut g_score = vec![u32::MAX; n];
        let mut parent = vec![usize::MAX; n];
        let mut closed = vec![false; n];
        // BinaryHeap with Reverse((f, g, node))
        let mut open = std::collections::BinaryHeap::new();
        let heuristic = |x: usize, y: usize| -> u32 {
            let dx = x.abs_diff(gx) as u32;
            let dy = y.abs_diff(gy) as u32;
            if allowdiag {
                let dmin = dx.min(dy);
                let dmax = dx.max(dy);
                dmin * 14 + (dmax - dmin) * 10
            } else {
                (dx + dy) * 10
            }
        };
        g_score[start] = 0;
        open.push(std::cmp::Reverse((heuristic(sx, sy), 0u32, start)));

        let dirs_4: [(isize, isize, u32); 4] = [(1, 0, 10), (-1, 0, 10), (0, 1, 10), (0, -1, 10)];
        let dirs_8: [(isize, isize, u32); 8] = [
            (1, 0, 10),
            (-1, 0, 10),
            (0, 1, 10),
            (0, -1, 10),
            (1, 1, 14),
            (1, -1, 14),
            (-1, 1, 14),
            (-1, -1, 14),
        ];
        let dirs: &[(isize, isize, u32)] = if allowdiag { &dirs_8 } else { &dirs_4 };

        let mut found = false;
        while let Some(std::cmp::Reverse((_, g, cur))) = open.pop() {
            if cur == goal {
                found = true;
                break;
            }
            if closed[cur] {
                continue;
            }
            closed[cur] = true;
            let cx = (cur % self.hcells) as isize;
            let cy = (cur / self.hcells) as isize;
            for &(dx, dy, cost) in dirs {
                let nx = cx + dx;
                let ny = cy + dy;
                if nx < 0 || ny < 0 || nx as usize >= self.hcells || ny as usize >= self.vcells {
                    continue;
                }
                let next = ny as usize * self.hcells + nx as usize;
                if closed[next] || self.cells[next] != 0 {
                    continue;
                }
                if dx != 0 && dy != 0 {
                    // Do not cut corners diagonally past blocked orthogonal cells
                    let a = cy as usize * self.hcells + nx as usize;
                    let b = ny as usize * self.hcells + cx as usize;
                    if self.cells[a] != 0 || self.cells[b] != 0 {
                        continue;
                    }
                }
                let ng = g.saturating_add(cost);
                if ng < g_score[next] {
                    g_score[next] = ng;
                    parent[next] = cur;
                    let f = ng.saturating_add(heuristic(nx as usize, ny as usize));
                    open.push(std::cmp::Reverse((f, ng, next)));
                }
            }
        }
        if !found {
            return None;
        }
        let mut cell_path = Vec::new();
        let mut cur = goal;
        while cur != start && cur != usize::MAX {
            cell_path.push(cur);
            cur = parent[cur];
        }
        cell_path.reverse();
        let mut pts = Vec::with_capacity(cell_path.len() + 2);
        pts.push([xstart, ystart]);
        for &idx in cell_path.iter().take(cell_path.len().saturating_sub(1)) {
            let x = (idx % self.hcells) as f64;
            let y = (idx / self.hcells) as f64;
            pts.push([
                self.left + (x + 0.5) * self.cellwidth,
                self.top + (y + 0.5) * self.cellheight,
            ]);
        }
        pts.push([xgoal, ygoal]);
        Some(pts)
    }
}

#[derive(Default)]
pub(crate) struct DataStructures {
    pub entries: FxHashMap<i32, DataStructure>,
    free: Vec<i32>,
    next: i32,
}

pub(crate) enum DataStructure {
    List(DsList),
    Map(DsMap),
    Priority(Vec<(Value, f64)>),
    Grid {
        width: usize,
        height: usize,
        cells: Vec<Value>,
    },
    Stack(Vec<Value>),
    Queue(VecDeque<Value>),
    MpGrid(MpGrid),
}

impl DataStructures {
    pub fn create(&mut self, data: DataStructure) -> Result<i32> {
        let id = if let Some(reused) = self.free.pop() {
            reused
        } else {
            let id = self.next;
            self.next = self
                .next
                .checked_add(1)
                .ok_or_else(|| Error::new("data structure id limit exceeded"))?;
            id
        };
        self.entries.insert(id, data);
        Ok(id)
    }

    pub fn destroy(&mut self, id: i32) {
        let mut stack = vec![id];
        let mut visited = FxHashSet::default();
        let mut freed = Vec::new();
        while let Some(cur) = stack.pop() {
            if !visited.insert(cur) {
                continue;
            }
            if let Some(ds) = self.entries.remove(&cur) {
                freed.push(cur);
                match ds {
                    DataStructure::Map(map) => {
                        for (_, val, nested) in map.iter() {
                            if nested != DsNested::None {
                                stack.push(val.id());
                            }
                        }
                    }
                    DataStructure::List(list) => {
                        for (&idx, &nested) in &list.nested {
                            if nested != DsNested::None {
                                if let Some(val) = list.items.get(idx) {
                                    stack.push(val.id());
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        // Push in reverse so the destroyed root `id` is reused first on the next `create()`.
        for cur in freed.into_iter().rev() {
            self.free.push(cur);
        }
    }

    pub fn list(&mut self, id: i32) -> Result<&mut DsList> {
        match self.entries.get_mut(&id) {
            Some(DataStructure::List(list)) => Ok(list),
            _ => Err(Error::new(format!("unknown list {id}"))),
        }
    }

    pub fn priority(&mut self, id: i32) -> Result<&mut Vec<(Value, f64)>> {
        match self.entries.get_mut(&id) {
            Some(DataStructure::Priority(queue)) => Ok(queue),
            _ => Err(Error::new(format!("unknown priority queue {id}"))),
        }
    }

    pub fn map(&mut self, id: i32) -> Result<&mut DsMap> {
        match self.entries.get_mut(&id) {
            Some(DataStructure::Map(map)) => Ok(map),
            _ => Err(Error::new(format!("unknown map {id}"))),
        }
    }

    pub fn grid(&mut self, id: i32) -> Result<(&mut usize, &mut usize, &mut Vec<Value>)> {
        match self.entries.get_mut(&id) {
            Some(DataStructure::Grid {
                width,
                height,
                cells,
            }) => Ok((width, height, cells)),
            _ => Err(Error::new(format!("unknown grid {id}"))),
        }
    }

    pub fn grid_clone(&self, id: i32) -> Result<(usize, usize, Vec<Value>)> {
        match self.entries.get(&id) {
            Some(DataStructure::Grid {
                width,
                height,
                cells,
            }) => Ok((*width, *height, cells.clone())),
            _ => Err(Error::new(format!("unknown grid {id}"))),
        }
    }

    pub fn stack(&mut self, id: i32) -> Result<&mut Vec<Value>> {
        match self.entries.get_mut(&id) {
            Some(DataStructure::Stack(stack)) => Ok(stack),
            _ => Err(Error::new(format!("unknown stack {id}"))),
        }
    }

    pub fn queue(&mut self, id: i32) -> Result<&mut VecDeque<Value>> {
        match self.entries.get_mut(&id) {
            Some(DataStructure::Queue(queue)) => Ok(queue),
            _ => Err(Error::new(format!("unknown queue {id}"))),
        }
    }

    pub fn mp_grid(&mut self, id: i32) -> Result<&mut MpGrid> {
        match self.entries.get_mut(&id) {
            Some(DataStructure::MpGrid(grid)) => Ok(grid),
            _ => Err(Error::new(format!("unknown mp_grid {id}"))),
        }
    }

    pub fn mp_grid_ref(&self, id: i32) -> Result<&MpGrid> {
        match self.entries.get(&id) {
            Some(DataStructure::MpGrid(grid)) => Ok(grid),
            _ => Err(Error::new(format!("unknown mp_grid {id}"))),
        }
    }

    pub fn map_to_json(&self, id: i32) -> Result<serde_json::Value> {
        self.map_to_json_depth(id, 0)
    }

    fn map_to_json_depth(&self, id: i32, depth: usize) -> Result<serde_json::Value> {
        if depth > 64 {
            return Ok(serde_json::Value::Null);
        }
        let Some(DataStructure::Map(map)) = self.entries.get(&id) else {
            return Err(Error::new(format!("unknown map {id}")));
        };
        let mut obj = serde_json::Map::new();
        for (k, v, nested) in map.iter() {
            let jv = match nested {
                DsNested::Map => self
                    .map_to_json_depth(v.id(), depth + 1)
                    .unwrap_or(serde_json::Value::Null),
                DsNested::List => self
                    .list_to_json_depth(v.id(), depth + 1)
                    .unwrap_or(serde_json::Value::Null),
                DsNested::None => value_to_json(v),
            };
            obj.insert(k.to_string(), jv);
        }
        Ok(serde_json::Value::Object(obj))
    }

    fn list_to_json_depth(&self, id: i32, depth: usize) -> Result<serde_json::Value> {
        if depth > 64 {
            return Ok(serde_json::Value::Null);
        }
        let Some(DataStructure::List(list)) = self.entries.get(&id) else {
            return Err(Error::new(format!("unknown list {id}")));
        };
        let mut out = Vec::with_capacity(list.items.len());
        for (idx, v) in list.items.iter().enumerate() {
            let jv = match list.get_nested(idx) {
                DsNested::Map => self
                    .map_to_json_depth(v.id(), depth + 1)
                    .unwrap_or(serde_json::Value::Null),
                DsNested::List => self
                    .list_to_json_depth(v.id(), depth + 1)
                    .unwrap_or(serde_json::Value::Null),
                DsNested::None => value_to_json(v),
            };
            out.push(jv);
        }
        Ok(serde_json::Value::Array(out))
    }
}

pub(crate) fn value_to_json(value: &Value) -> serde_json::Value {
    use serde_json::Value as Json;
    match value {
        Value::Undefined => Json::Null,
        Value::Bool(b) => Json::Bool(*b),
        Value::Int(i) => Json::from(*i),
        Value::Long(l) => Json::from(*l),
        Value::Real(r) => serde_json::Number::from_f64(*r)
            .map(Json::Number)
            .unwrap_or(Json::Null),
        Value::Text(s) => Json::String(s.to_string()),
        Value::Array(items) => Json::Array(items.borrow().iter().map(value_to_json).collect()),
        Value::Struct(fields) => {
            let mut obj = serde_json::Map::new();
            for (k, v) in fields.borrow().iter() {
                obj.insert(k.to_string(), value_to_json(v));
            }
            Json::Object(obj)
        }
        other => Json::String(other.to_string()),
    }
}

// === GameMaker hex serialization for ds_list / ds_map / ds_grid ===

fn write_ds_value(out: &mut Vec<u8>, v: &Value) {
    match v {
        Value::Text(s) => {
            out.extend_from_slice(&1u32.to_le_bytes());
            let bytes = s.as_bytes();
            out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            out.extend_from_slice(bytes);
        }
        Value::Long(l) => {
            out.extend_from_slice(&10u32.to_le_bytes());
            out.extend_from_slice(&l.to_le_bytes());
        }
        Value::Undefined => {
            out.extend_from_slice(&5u32.to_le_bytes());
        }
        _ => {
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&v.real().to_le_bytes());
        }
    }
}

fn read_u32_le(data: &[u8], pos: &mut usize) -> Option<u32> {
    if *pos + 4 > data.len() {
        return None;
    }
    let v = u32::from_le_bytes([data[*pos], data[*pos + 1], data[*pos + 2], data[*pos + 3]]);
    *pos += 4;
    Some(v)
}

fn read_ds_value(data: &[u8], pos: &mut usize) -> Option<Value> {
    let tag = read_u32_le(data, pos)?;
    match tag {
        0 | 13 => {
            if *pos + 8 > data.len() {
                return None;
            }
            let r = f64::from_le_bytes(data[*pos..*pos + 8].try_into().ok()?);
            *pos += 8;
            if tag == 13 {
                Some(Value::Bool(r > 0.5))
            } else {
                Some(Value::Real(r))
            }
        }
        1 => {
            let len = read_u32_le(data, pos)? as usize;
            if *pos + len > data.len() {
                return None;
            }
            let s = String::from_utf8_lossy(&data[*pos..*pos + len]);
            *pos += len;
            Some(Value::Text(Arc::from(s.as_ref())))
        }
        5 => Some(Value::Undefined),
        7 => {
            let i = read_u32_le(data, pos)? as i32;
            Some(Value::Int(i))
        }
        10 => {
            if *pos + 8 > data.len() {
                return None;
            }
            let l = i64::from_le_bytes(data[*pos..*pos + 8].try_into().ok()?);
            *pos += 8;
            Some(Value::Long(l))
        }
        _ => None,
    }
}

pub(crate) fn serialize_ds_list(list: &DsList) -> String {
    let mut out = Vec::with_capacity(8 + list.items.len() * 12);
    out.extend_from_slice(&300u32.to_le_bytes());
    out.extend_from_slice(&(list.items.len() as u32).to_le_bytes());
    for item in &list.items {
        write_ds_value(&mut out, item);
    }
    hex_upper(&out)
}

pub(crate) fn deserialize_ds_list(text: &str, list: &mut DsList) -> bool {
    let Some(bytes) = hex_decode(text.trim()) else {
        return false;
    };
    let mut pos = 0;
    let Some(version) = read_u32_le(&bytes, &mut pos) else {
        return false;
    };
    let Some(count) = read_u32_le(&bytes, &mut pos) else {
        return false;
    };
    if count as usize > crate::vm::ARRAY_LIMIT {
        return false;
    }
    let mut items = Vec::with_capacity((count as usize).min(4096));
    if version < 200 {
        // Legacy format (version 100/101): raw f64s or strings
        for _ in 0..count {
            if let Some(v) = read_ds_value(&bytes, &mut pos) {
                items.push(v);
            } else {
                break;
            }
        }
    } else {
        for _ in 0..count {
            let Some(v) = read_ds_value(&bytes, &mut pos) else {
                return false;
            };
            items.push(v);
        }
    }
    list.clear();
    list.items = items;
    true
}

pub(crate) fn serialize_ds_map(map: &DsMap) -> String {
    let mut out = Vec::with_capacity(8 + map.len() * 24);
    out.extend_from_slice(&301u32.to_le_bytes());
    out.extend_from_slice(&(map.len() as u32).to_le_bytes());
    for (k, v, _) in map.iter() {
        write_ds_value(&mut out, k);
        write_ds_value(&mut out, v);
    }
    hex_upper(&out)
}

pub(crate) fn deserialize_ds_map(text: &str, map: &mut DsMap) -> bool {
    let Some(bytes) = hex_decode(text.trim()) else {
        return false;
    };
    let mut pos = 0;
    let Some(_version) = read_u32_le(&bytes, &mut pos) else {
        return false;
    };
    let Some(count) = read_u32_le(&bytes, &mut pos) else {
        return false;
    };
    if count as usize > crate::vm::ARRAY_LIMIT {
        return false;
    }
    let mut pairs = Vec::with_capacity((count as usize).min(4096));
    for _ in 0..count {
        let Some(k) = read_ds_value(&bytes, &mut pos) else {
            return false;
        };
        let Some(v) = read_ds_value(&bytes, &mut pos) else {
            return false;
        };
        pairs.push((k, v));
    }
    map.clear();
    for (k, v) in pairs {
        map.set(k, v);
    }
    true
}

pub(crate) fn serialize_ds_grid(width: usize, height: usize, cells: &[Value]) -> String {
    let mut out = Vec::with_capacity(12 + cells.len() * 12);
    out.extend_from_slice(&300u32.to_le_bytes());
    out.extend_from_slice(&(width as u32).to_le_bytes());
    out.extend_from_slice(&(height as u32).to_le_bytes());
    for x in 0..width {
        for y in 0..height {
            write_ds_value(&mut out, &cells[y * width + x]);
        }
    }
    hex_upper(&out)
}

pub(crate) fn deserialize_ds_grid(
    text: &str,
    width: &mut usize,
    height: &mut usize,
    cells: &mut Vec<Value>,
) -> bool {
    let Some(bytes) = hex_decode(text.trim()) else {
        return false;
    };
    let mut pos = 0;
    let Some(_version) = read_u32_le(&bytes, &mut pos) else {
        return false;
    };
    let Some(w) = read_u32_le(&bytes, &mut pos) else {
        return false;
    };
    let Some(h) = read_u32_le(&bytes, &mut pos) else {
        return false;
    };
    let (w, h) = (w as usize, h as usize);
    let Some(total) = w.checked_mul(h) else {
        return false;
    };
    if total > crate::vm::ARRAY_LIMIT {
        return false;
    }
    let mut out = vec![Value::Int(0); total];
    for x in 0..w {
        for y in 0..h {
            let Some(v) = read_ds_value(&bytes, &mut pos) else {
                return false;
            };
            out[y * w + x] = v;
        }
    }
    *width = w;
    *height = h;
    *cells = out;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ds_map_o1_order_and_deletion() {
        let mut map = DsMap::default();
        map.set(Value::Text(Arc::from("a")), Value::Int(1));
        map.set(Value::Int(2), Value::Text(Arc::from("two")));
        map.set(Value::Text(Arc::from("c")), Value::Int(3));
        // Numeric normalization: Real(2.0) matches Int(2)
        assert_eq!(map.get(&Value::Real(2.0)).unwrap().to_string(), "two");
        assert_eq!(map.first_key().unwrap().to_string(), "a");
        assert_eq!(map.last_key().unwrap().to_string(), "c");
        assert_eq!(
            map.next_key(&Value::Text(Arc::from("a"))).unwrap().id(),
            2
        );
        assert_eq!(
            map.prev_key(&Value::Text(Arc::from("c"))).unwrap().id(),
            2
        );
        map.delete(&Value::Real(2.0));
        assert_eq!(map.len(), 2);
        assert_eq!(
            map.next_key(&Value::Text(Arc::from("a"))).unwrap().to_string(),
            "c"
        );
        assert_eq!(
            map.prev_key(&Value::Text(Arc::from("c"))).unwrap().to_string(),
            "a"
        );
        // Round-trip serialization
        let hex = serialize_ds_map(&map);
        let mut restored = DsMap::default();
        assert!(deserialize_ds_map(&hex, &mut restored));
        assert_eq!(restored.len(), 2);
        assert_eq!(restored.get(&Value::Text(Arc::from("c"))).unwrap().id(), 3);
    }
}

#[cfg(test)]
mod ds_id_reuse_tests {
    use super::*;

    #[test]
    fn destroy_then_create_reuses_freed_id_like_gms2() {
        let mut ds = DataStructures::default();
        let a = ds.create(DataStructure::List(DsList::default())).unwrap();
        let b = ds.create(DataStructure::List(DsList::default())).unwrap();
        assert_ne!(a, b);
        ds.destroy(b);
        let c = ds.create(DataStructure::List(DsList::default())).unwrap();
        assert_eq!(c, b, "GMS2 reuses immediately destroyed ds_list slot");
    }
}
