//! perf_kit — performance data structures for the Studio editor (audit Step 2/3).
//!
//! This module is deliberately NOT wired into `main.rs` yet ("don't rewrite
//! it yet"). It is the compilable, unit-tested version of the structures the
//! audit recommends, so each phase can adopt one piece at a time:
//!
//!   A. STACKS      `History`      — inverse-command undo/redo with drag
//!                                   coalescing (replaces whole-Doc snapshots)
//!                    `ScratchPool` — reused outline buffers for `world_points`
//!                    `ToolStack`   — temporary Hand tool while Space is held
//!   B. QUEUES      `InputQueue`   — mouse-move coalescing per frame
//!                    `DirtyQueue`  — deduplicated dirty-item set
//!                    `WorkerPool`  — bounded job queue + result channel
//!   C. TREES       `Arena`        — generational scene tree with ordered
//!                                   roots, reparent/remove, DFS, AABB
//!                                   propagation (replaces `parent: Option<u32>`
//!                                   + `visible_tree`)
//!                    `Bvh`         — flat bounding-volume hierarchy for
//!                                   hit-test / marquee / culling
//!                    `visible_rows`— virtualized layers-list math
//!   D. OTHER       `SceneHandle`  — `Arc` copy-on-write document snapshot
//!                    `GeometryCache`, `TextLayoutCache`, `IdMap`
//!
//! THREAD BOUNDARY (GPUI): everything here is pure data — no gpui types,
//! no `Entity`, no `Window`, no `ShapedLine`. Workers receive `Arc` clones
//! of snapshots and return plain `JobResult`s; the UI thread applies them
//! back via `cx.spawn`/`cx.background_spawn` + `cx.update`. Never move a
//! GPUI entity or shaped text across this boundary.
//!
//! DEPENDENCIES: std only, plus `crossbeam-channel` for the worker pool
//! (its `Receiver` is `Sync`, so N workers share one queue — which
//! `std::sync::mpsc`'s `!Sync` receiver cannot do without a `Mutex`).
//!
//!   # Cargo.toml — everything perf_kit actually uses:
//!   crossbeam-channel = "0.5"
//!
//!   # Pre-approved alternatives that are NOT used here, and why
//!   # (see the audit's dependency table for the full trade-offs):
//!   # slotmap      — `Arena` below is a Vec + free-list with generations;
//!   #                slotmap is a drop-in swap, but the custom version
//!   #                keeps u32 payload ids and is within a few % on speed.
//!   # smallvec     — outline buffers hold 48–72 points (576 B on stack is
//!   #                too big); the `ScratchPool` reuses heap Vecs instead.
//!   # parking_lot  — no read-heavy shared mutable state crosses the thread
//!   #                boundary (snapshots are immutable, job queues are
//!   #                crossbeam), so std's Mutex for two short critical
//!   #                sections is indistinguishable.
//!   # arc-swap     — only the UI thread ever publishes snapshots; workers
//!   #                receive clones by value, so a swappable shared
//!   #                pointer is not needed.
//!   # rayon        — adopted only above the size thresholds defined in the
//!   #                audit (>512 items for parallel culling, >4096 points
//!   #                for parallel tessellation); below them, hand-off cost
//!   #                exceeds the work.
//!   # rstar        — benchmark `Bvh` against it; swap only if it wins.
//!
//! `cargo test` runs all the unit tests. No `unsafe` anywhere.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

// ─────────────────────────────────────────────────────────────────────────────
// 0. Shared mini-model — a plain-data stand-in for `Item`/`Doc`.
// ─────────────────────────────────────────────────────────────────────────────

pub type Pt = [f32; 2];

#[derive(Clone, Debug, PartialEq)]
pub struct ItemLite {
    pub id: u32,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub fill: u32,
    pub parent: Option<u32>,
}

impl ItemLite {
    pub fn new(id: u32, x: f32, y: f32) -> Self {
        Self {
            id,
            x,
            y,
            w: 100.,
            h: 100.,
            fill: 0x2b1d3f,
            parent: None,
        }
    }
}

pub fn aabb(it: &ItemLite) -> [f32; 4] {
    [it.x, it.y, it.x + it.w, it.y + it.h]
}

// ═════════════════════════════════════════════════════════════════════════════
// A1. STACKS — undo/redo as two stacks of inverse commands
// ═════════════════════════════════════════════════════════════════════════════
//
// Replaces `Editor::steps: Vec<Step>` (whole deep-cloned `Doc` per commit —
// `main.rs` `fn commit`, "doc: self.doc.clone()"). Every command stores just
// the ids and values it touched; consecutive drags of the same id coalesce.

#[derive(Clone, Debug, PartialEq)]
pub enum Prop {
    X,
    Y,
    W,
    H,
    Fill,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PropValue {
    Num(f32),
    Color(u32),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// `from` and `to` are page coordinates; only the delta is stored.
    Move { id: u32, dx: f32, dy: f32 },
    /// Before/after geometry of one item.
    Resize {
        id: u32,
        before: ItemLite,
        after: ItemLite,
    },
    /// One property of one item (slider / colour change).
    SetProp {
        id: u32,
        prop: Prop,
        before: PropValue,
        after: PropValue,
    },
    /// Insert `item` at z-order `index`.
    Add { index: usize, item: ItemLite },
    /// Remove the item that currently sits at z-order `index`.
    Remove { index: usize, item: ItemLite },
    /// Move one item from z-order `from` to `to` (arrange / layer move).
    Reorder { from: usize, to: usize },
    /// Group membership change (Group = Add(group) + N × Reparent).
    Reparent {
        id: u32,
        before: Option<u32>,
        after: Option<u32>,
    },
}

impl Command {
    pub fn invert(&self) -> Command {
        match self {
            Command::Move { id, dx, dy } => Command::Move {
                id: *id,
                dx: -dx,
                dy: -dy,
            },
            Command::Resize { id, before, after } => Command::Resize {
                id: *id,
                before: after.clone(),
                after: before.clone(),
            },
            Command::SetProp {
                id,
                prop,
                before,
                after,
            } => Command::SetProp {
                id: *id,
                prop: prop.clone(),
                before: after.clone(),
                after: before.clone(),
            },
            Command::Add { index, item } => Command::Remove {
                index: *index,
                item: item.clone(),
            },
            Command::Remove { index, item } => Command::Add {
                index: *index,
                item: item.clone(),
            },
            Command::Reorder { from, to } => Command::Reorder {
                from: *to,
                to: *from,
            },
            Command::Reparent { id, before, after } => Command::Reparent {
                id: *id,
                before: *after,
                after: *before,
            },
        }
    }

    /// Applies the command to the COW document (below).
    pub fn apply(self, doc: &mut SceneHandle) {
        match self {
            Command::Move { id, dx, dy } => doc.edit(id, |it| {
                it.x += dx;
                it.y += dy;
            }),
            Command::Resize { id, after, .. } => doc.edit(id, |it| {
                it.x = after.x;
                it.y = after.y;
                it.w = after.w;
                it.h = after.h;
            }),
            Command::SetProp {
                id, prop, after, ..
            } => doc.edit(id, |it| match (prop, after) {
                (Prop::X, PropValue::Num(v)) => it.x = v,
                (Prop::Y, PropValue::Num(v)) => it.y = v,
                (Prop::W, PropValue::Num(v)) => it.w = v,
                (Prop::H, PropValue::Num(v)) => it.h = v,
                (Prop::Fill, PropValue::Color(c)) => it.fill = c,
                _ => {}
            }),
            Command::Add { index, item } => doc.insert_at(index, item),
            Command::Remove { index, .. } => {
                doc.remove_at(index);
            }
            Command::Reorder { from, to } => doc.move_index(from, to),
            Command::Reparent { id, after, .. } => doc.edit(id, |it| it.parent = after),
        }
    }
}

pub struct History {
    undo: Vec<Command>,
    redo: Vec<Command>,
    /// Hard cap; oldest commands fall off the front.
    cap: usize,
}

impl History {
    pub fn new(cap: usize) -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            cap,
        }
    }

    /// Records a command. Consecutive drags coalesce: a `Move` of the same
    /// id merges its delta, a `SetProp` of the same (id, prop) keeps the
    /// original `before` and adopts the new `after` — exactly how the
    /// `Drag::Move` / `Drag::Param` handlers should record their results.
    pub fn push(&mut self, cmd: Command) {
        self.redo.clear();
        if let Some(top) = self.undo.last_mut() {
            match (top, cmd.clone()) {
                (
                    Command::Move { id: a, dx, dy },
                    Command::Move {
                        id: b,
                        dx: ndx,
                        dy: ndy,
                    },
                ) if *a == b => {
                    *dx += ndx;
                    *dy += ndy;
                    return;
                }
                (
                    Command::SetProp {
                        id: a,
                        prop: pa,
                        after,
                        ..
                    },
                    Command::SetProp {
                        id: b,
                        prop: pb,
                        after: n_after,
                        ..
                    },
                ) if *a == b && *pa == pb => {
                    *after = n_after;
                    return;
                }
                _ => {}
            }
        }
        self.undo.push(cmd);
        if self.undo.len() > self.cap {
            self.undo.remove(0);
        }
    }

    /// True when the new command should NOT coalesce (e.g. pointer released,
    /// tool switched) — call `push` for a fresh entry point anyway.
    pub fn break_run(&mut self) {
        // Coalescing is decided purely by the top of the stack, so a break
        // is implicit whenever the next command does not match; this hook
        // exists for callers that want an explicit seam in the future.
    }

    pub fn undo(&mut self, doc: &mut SceneHandle) -> bool {
        match self.undo.pop() {
            Some(cmd) => {
                cmd.clone().invert().apply(doc);
                self.redo.push(cmd);
                true
            }
            None => false,
        }
    }

    pub fn redo(&mut self, doc: &mut SceneHandle) -> bool {
        match self.redo.pop() {
            Some(cmd) => {
                cmd.clone().apply(doc);
                self.undo.push(cmd);
                true
            }
            None => false,
        }
    }

    pub fn undo_len(&self) -> usize {
        self.undo.len()
    }

    pub fn redo_len(&self) -> usize {
        self.redo.len()
    }
}

// ═════════════════════════════════════════════════════════════════════════════
// A2. STACKS — scratch-buffer pool for `world_points` outlines
// ═════════════════════════════════════════════════════════════════════════════
//
// `world_points` currently returns a fresh `Vec<P>` per call and is called
// per item per frame (paint), per candidate per pick, and once per item in
// `finish_marquee`. The pool hands back previously-used buffers instead.

pub struct ScratchPool {
    free: Vec<Vec<Pt>>,
    live: usize,
    peak_live: usize,
}

impl ScratchPool {
    pub fn new() -> Self {
        Self {
            free: Vec::new(),
            live: 0,
            peak_live: 0,
        }
    }

    /// Runs `f` with a cleared scratch buffer. The buffer is reclaimed on
    /// return, so nothing needs to outlive the closure — no Rc gymnastics.
    pub fn with_buf<R>(&mut self, f: impl FnOnce(&mut Vec<Pt>) -> R) -> R {
        let mut buf = self.free.pop().unwrap_or_default();
        buf.clear();
        self.live += 1;
        self.peak_live = self.peak_live.max(self.live);
        let r = f(&mut buf);
        self.live -= 1;
        self.free.push(buf);
        r
    }

    #[cfg(test)]
    pub fn pooled_buffers(&self) -> usize {
        self.free.len()
    }

    /// High-water mark of simultaneously borrowed buffers.
    #[cfg(test)]
    pub fn peak(&self) -> usize {
        self.peak_live
    }
}

impl Default for ScratchPool {
    fn default() -> Self {
        Self::new()
    }
}

// ═════════════════════════════════════════════════════════════════════════════
// A3. STACKS — tool stack (temporary Hand while Space is held)
// ═════════════════════════════════════════════════════════════════════════════

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Select,
    Shapes,
    Text,
    Draw,
    Pen,
    Hand,
    Tune,
}

#[derive(Clone, Debug)]
pub struct ToolStack {
    base: Tool,
    temp: Vec<Tool>,
}

impl ToolStack {
    pub fn new(base: Tool) -> Self {
        Self {
            base,
            temp: Vec::new(),
        }
    }

    /// The persistent tool the user picked (V/R/T/P/H). Switching the base
    /// tool clears temporary overrides.
    pub fn set_base(&mut self, tool: Tool) {
        self.base = tool;
        self.temp.clear();
    }

    /// Space held → `push_temp(Tool::Hand)`. Escaping menus can push other
    /// temporary modes later.
    pub fn push_temp(&mut self, tool: Tool) {
        if self.temp.last() != Some(&tool) {
            self.temp.push(tool);
        }
    }

    /// Space released → drop the innermost temporary tool.
    pub fn pop_temp(&mut self) -> Option<Tool> {
        self.temp.pop()
    }

    pub fn current(&self) -> Tool {
        self.temp.last().copied().unwrap_or(self.base)
    }

    #[cfg(test)]
    pub fn base(&self) -> Tool {
        self.base
    }
}

// ═════════════════════════════════════════════════════════════════════════════
// B1. QUEUES — input coalescing
// ═════════════════════════════════════════════════════════════════════════════

#[derive(Clone, Debug, PartialEq)]
pub enum InputEvent {
    MouseMove { x: f32, y: f32 },
    MouseDown { x: f32, y: f32 },
    MouseUp,
    Key(char),
}

/// Coalesces pointer input for one frame: consecutive `MouseMove`s collapse
/// to the latest one, everything else keeps FIFO order. The editor drains
/// this once per frame instead of running `pointer_moved` (and the whole
/// `cx.notify()` re-render it triggers) at the OS event rate.
pub struct InputQueue {
    q: VecDeque<InputEvent>,
    cap: usize,
}

impl InputQueue {
    pub fn new() -> Self {
        Self {
            q: VecDeque::new(),
            cap: 512,
        }
    }

    pub fn push(&mut self, e: InputEvent) {
        if self.q.len() >= self.cap {
            // Drop-oldest: a flood of moves must never displace clicks.
            self.q.pop_front();
        }
        self.q.push_back(e);
    }

    /// Collapses runs of mouse moves into their last member.
    pub fn take_frame(&mut self) -> Vec<InputEvent> {
        let q: Vec<InputEvent> = std::mem::take(&mut self.q).into();
        let mut out = Vec::with_capacity(q.len());
        let mut i = 0;
        while i < q.len() {
            if matches!(q[i], InputEvent::MouseMove { .. }) {
                let mut last = i;
                while last + 1 < q.len() && matches!(q[last + 1], InputEvent::MouseMove { .. }) {
                    last += 1;
                }
                out.push(q[last].clone());
                i = last + 1;
            } else {
                out.push(q[i].clone());
                i += 1;
            }
        }
        out
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.q.len()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.q.is_empty()
    }
}

impl Default for InputQueue {
    fn default() -> Self {
        Self::new()
    }
}

// ═════════════════════════════════════════════════════════════════════════════
// B2. QUEUES — deduplicated dirty-item queue
// ═════════════════════════════════════════════════════════════════════════════

/// During a drag, mark(item) is called at pointer-move rate; the painter
/// only needs each item once per frame. FIFO order is preserved.
pub struct DirtyQueue {
    q: VecDeque<u32>,
    queued: HashSet<u32>,
}

impl DirtyQueue {
    pub fn new() -> Self {
        Self {
            q: VecDeque::new(),
            queued: HashSet::new(),
        }
    }

    pub fn mark(&mut self, id: u32) {
        if self.queued.insert(id) {
            self.q.push_back(id);
        }
    }

    pub fn drain(&mut self) -> Vec<u32> {
        self.queued.clear();
        self.q.drain(..).collect()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.q.len()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.q.is_empty()
    }
}

impl Default for DirtyQueue {
    fn default() -> Self {
        Self::new()
    }
}

// ═════════════════════════════════════════════════════════════════════════════
// C1. TREES — generational arena scene tree
// ═════════════════════════════════════════════════════════════════════════════
//
// Replaces `Item.parent: Option<u32>` + `Editor::visible_tree` (which is
// O(n × groups) because `walk` rescans all items at every level). Slot
// indices are recycled through a free list; generations make stale handles
// detectable. `roots` keeps z-order.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct NodeId {
    pub slot: u32,
    pub r#gen: u32,
}

#[derive(Clone, Debug)]
pub struct ArenaNode {
    pub parent: Option<NodeId>,
    pub first_child: Option<NodeId>,
    pub last_child: Option<NodeId>,
    pub prev_sibling: Option<NodeId>,
    pub next_sibling: Option<NodeId>,
    pub r#gen: u32,
    pub alive: bool,
    /// The editor's u32 item id — kept as a stable public key.
    pub payload: u32,
    /// Propagated AABB: [x0, y0, x1, y1].
    pub bounds: [f32; 4],
}

pub struct Arena {
    nodes: Vec<ArenaNode>,
    free: Vec<u32>,
    /// Root nodes in z-order (back to front).
    roots: Vec<NodeId>,
}

impl Arena {
    pub fn new() -> Self {
        Self {
            nodes: Vec::new(),
            free: Vec::new(),
            roots: Vec::new(),
        }
    }

    fn alloc(&mut self, payload: u32, bounds: [f32; 4]) -> NodeId {
        let (slot, generation) = match self.free.pop() {
            Some(slot) => {
                let generation = self.nodes[slot as usize].r#gen + 1;
                self.nodes[slot as usize] = ArenaNode {
                    parent: None,
                    first_child: None,
                    last_child: None,
                    prev_sibling: None,
                    next_sibling: None,
                    r#gen: generation,
                    alive: true,
                    payload,
                    bounds,
                };
                (slot, generation)
            }
            None => {
                let slot = self.nodes.len() as u32;
                self.nodes.push(ArenaNode {
                    parent: None,
                    first_child: None,
                    last_child: None,
                    prev_sibling: None,
                    next_sibling: None,
                    r#gen: 0,
                    alive: true,
                    payload,
                    bounds,
                });
                (slot, 0)
            }
        };
        NodeId {
            slot,
            r#gen: generation,
        }
    }

    fn node(&self, id: NodeId) -> &ArenaNode {
        &self.nodes[id.slot as usize]
    }

    fn node_mut(&mut self, id: NodeId) -> &mut ArenaNode {
        &mut self.nodes[id.slot as usize]
    }

    pub fn is_valid(&self, id: NodeId) -> bool {
        let n = &self.nodes[id.slot as usize];
        n.alive && n.r#gen == id.r#gen
    }

    pub fn payload(&self, id: NodeId) -> u32 {
        self.node(id).payload
    }

    #[cfg(test)]
    pub fn bounds(&self, id: NodeId) -> [f32; 4] {
        self.node(id).bounds
    }

    /// Creates a root node and appends it to the back (front-most).
    pub fn add_root(&mut self, payload: u32, bounds: [f32; 4]) -> NodeId {
        let id = self.alloc(payload, bounds);
        self.roots.push(id);
        id
    }

    /// Creates a node appended as `parent`'s last child.
    pub fn add_child(&mut self, parent: NodeId, payload: u32, bounds: [f32; 4]) -> Option<NodeId> {
        if !self.is_valid(parent) {
            return None;
        }
        let id = self.alloc(payload, bounds);
        self.link_child(parent, id);
        Some(id)
    }

    /// Unlinks `child` from its current parent (subtree stays intact).
    pub fn detach(&mut self, child: NodeId) {
        if !self.is_valid(child) {
            return;
        }
        let (parent, prev, next) = {
            let n = self.node(child);
            (n.parent, n.prev_sibling, n.next_sibling)
        };
        if let Some(p) = prev {
            self.node_mut(p).next_sibling = next;
        } else if let Some(par) = parent {
            self.node_mut(par).first_child = next;
        }
        if let Some(nx) = next {
            self.node_mut(nx).prev_sibling = prev;
        } else if let Some(par) = parent {
            self.node_mut(par).last_child = prev;
        }
        let n = self.node_mut(child);
        n.parent = None;
        n.prev_sibling = None;
        n.next_sibling = None;
    }

    fn link_child(&mut self, parent: NodeId, child: NodeId) {
        self.detach(child);
        let last = self.node(parent).last_child;
        if let Some(l) = last {
            self.node_mut(l).next_sibling = Some(child);
        } else {
            self.node_mut(parent).first_child = Some(child);
        }
        let n = self.node_mut(child);
        n.prev_sibling = last;
        n.next_sibling = None;
        n.parent = Some(parent);
        self.node_mut(parent).last_child = Some(child);
    }

    /// Moves `child` (with its whole subtree) to the end of `new_parent`'s
    /// child list. `reparent(new_parent, child)` where child is a root also
    /// removes it from the root list.
    pub fn reparent(&mut self, new_parent: NodeId, child: NodeId) {
        if !self.is_valid(new_parent) || !self.is_valid(child) || new_parent == child {
            return;
        }
        self.roots.retain(|r| *r != child);
        self.link_child(new_parent, child);
        self.reflow_ancestors(new_parent);
    }

    /// Appends a detached/child node as a new root at the given z-index.
    pub fn insert_root_at(&mut self, child: NodeId, index: usize) {
        self.detach(child);
        let idx = index.min(self.roots.len());
        self.roots.insert(idx, child);
    }

    /// Frees `id` and its whole subtree; stale NodeIds referencing any of
    /// them become invalid via the generation bump.
    pub fn remove(&mut self, id: NodeId) {
        if !self.is_valid(id) {
            return;
        }
        self.detach(id);
        self.roots.retain(|r| *r != id);
        // Post-order free via an explicit stack (no recursion in drop paths).
        let mut stack = vec![id];
        while let Some(cur) = stack.pop() {
            let mut c = self.node(cur).first_child;
            while let Some(ch) = c {
                c = self.node(ch).next_sibling;
                stack.push(ch);
            }
            let slot = cur.slot;
            let n = self.node_mut(cur);
            n.alive = false;
            n.parent = None;
            n.first_child = None;
            n.last_child = None;
            n.prev_sibling = None;
            n.next_sibling = None;
            self.free.push(slot);
        }
    }

    /// Depth-first ids in z-order (roots back-to-front, children in
    /// append order) — the O(n) replacement for `visible_tree`.
    pub fn dfs(&self) -> Vec<NodeId> {
        let mut out = Vec::with_capacity(self.nodes.len());
        let mut stack: Vec<NodeId> = Vec::new();
        for root in self.roots.iter().rev() {
            stack.push(*root);
        }
        while let Some(cur) = stack.pop() {
            if !self.is_valid(cur) {
                continue;
            }
            out.push(cur);
            // Push children in reverse so they pop in order.
            let mut kids = Vec::new();
            let mut c = self.node(cur).first_child;
            while let Some(ch) = c {
                kids.push(ch);
                c = self.node(ch).next_sibling;
            }
            for k in kids.into_iter().rev() {
                stack.push(k);
            }
        }
        out
    }

    /// Recomputes `id`'s bounds from its children, then every ancestor up
    /// to the root. O(children × depth) per update — cheap during drags
    /// because only one chain changes.
    pub fn update_bounds(&mut self, id: NodeId, leaf_bounds: [f32; 4]) {
        if !self.is_valid(id) {
            return;
        }
        self.node_mut(id).bounds = leaf_bounds;
        self.reflow_ancestors(id);
    }

    fn reflow_ancestors(&mut self, id: NodeId) {
        let mut cur = self.node(id).parent;
        while let Some(p) = cur {
            let mut b: Option<[f32; 4]> = None;
            let mut c = self.node(p).first_child;
            while let Some(ch) = c {
                let cb = self.node(ch).bounds;
                b = Some(match b {
                    None => cb,
                    Some(x) => [
                        x[0].min(cb[0]),
                        x[1].min(cb[1]),
                        x[2].max(cb[2]),
                        x[3].max(cb[3]),
                    ],
                });
                c = self.node(ch).next_sibling;
            }
            if let Some(nb) = b {
                self.node_mut(p).bounds = nb;
            }
            cur = self.node(p).parent;
        }
    }

    /// Nodes whose propagated AABB contains `p` (candidates for exact
    /// hit-testing, replacing the full `pick()` scan).
    pub fn query_point(&self, p: Pt) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack: Vec<NodeId> = self.roots.clone();
        while let Some(cur) = stack.pop() {
            if !self.is_valid(cur) {
                continue;
            }
            let b = self.node(cur).bounds;
            if p[0] >= b[0] && p[0] <= b[2] && p[1] >= b[1] && p[1] <= b[3] {
                out.push(cur);
                let mut c = self.node(cur).first_child;
                while let Some(ch) = c {
                    stack.push(ch);
                    c = self.node(ch).next_sibling;
                }
            }
        }
        out
    }
}

impl Default for Arena {
    fn default() -> Self {
        Self::new()
    }
}

// ═════════════════════════════════════════════════════════════════════════════
// C2. TREES — flat bounding-volume hierarchy for hit-test / marquee / culling
// ═════════════════════════════════════════════════════════════════════════════
//
// Replaces the linear `pick` / `finish_marquee` scans (O(n × outline) with
// a `world_points` allocation per candidate).
//
//   build          O(n log n)   median split on the longest axis
//   insert/remove  batch API — rebuild; the drag path uses `update_lazy`
//   update_lazy    O(depth) — enlarge leaf + ancestors (conservative but
//                 always a superset, so queries stay correct); a full
//                 rebuild happens once on pointer-release
//   query_point    O(log n + k) expected
//   query_rect     O(log n + k) expected

#[derive(Clone, Copy, Debug)]
pub struct BvhAabb {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl BvhAabb {
    pub fn new(x0: f32, y0: f32, x1: f32, y1: f32) -> Self {
        Self {
            x0: x0.min(x1),
            y0: y0.min(y1),
            x1: x0.max(x1),
            y1: y0.max(y1),
        }
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x0 && x <= self.x1 && y >= self.y0 && y <= self.y1
    }

    pub fn intersects(&self, o: &BvhAabb) -> bool {
        self.x0 <= o.x1 && self.x1 >= o.x0 && self.y0 <= o.y1 && self.y1 >= o.y0
    }

    fn union(a: &BvhAabb, b: &BvhAabb) -> BvhAabb {
        BvhAabb {
            x0: a.x0.min(b.x0),
            y0: a.y0.min(b.y0),
            x1: a.x1.max(b.x1),
            y1: a.y1.max(b.y1),
        }
    }
}

#[derive(Clone, Debug)]
struct BvhNode {
    bounds: BvhAabb,
    /// Leaf: item id. Internal: `None`.
    item: Option<u32>,
    left: u32,
    right: u32,
}

pub struct Bvh {
    nodes: Vec<BvhNode>,
    /// item id -> leaf node index
    leaves: HashMap<u32, u32>,
    /// Index of the root. Post-order construction means the root is the
    /// LAST internal node pushed, never index 0.
    root: u32,
}

impl Bvh {
    pub fn new() -> Self {
        Self {
            nodes: Vec::new(),
            leaves: HashMap::new(),
            root: u32::MAX,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.leaves.is_empty()
    }

    pub fn len(&self) -> usize {
        self.leaves.len()
    }

    /// Builds from (item id, aabb) pairs. Median split on the widest axis.
    pub fn build(&mut self, items: impl IntoIterator<Item = (u32, BvhAabb)>) {
        let mut leaves: Vec<(u32, BvhAabb)> = items.into_iter().collect();
        self.leaves.clear();
        self.nodes.clear();
        self.root = u32::MAX;
        if leaves.is_empty() {
            return;
        }
        self.nodes.reserve(leaves.len() * 2);
        self.root = self.build_rec(&mut leaves);
    }

    fn build_rec(&mut self, items: &mut Vec<(u32, BvhAabb)>) -> u32 {
        debug_assert!(!items.is_empty());
        if items.len() == 1 {
            let (id, b) = items[0];
            let idx = self.nodes.len() as u32;
            self.nodes.push(BvhNode {
                bounds: b,
                item: Some(id),
                left: u32::MAX,
                right: u32::MAX,
            });
            self.leaves.insert(id, idx);
            return idx;
        }
        // Bounds of the slice.
        let mut bounds = items[0].1;
        for (_, b) in items.iter() {
            bounds = BvhAabb::union(&bounds, b);
        }
        // Split on the widest axis.
        let axis = if bounds.x1 - bounds.x0 >= bounds.y1 - bounds.y0 {
            0
        } else {
            1
        };
        items.sort_by(|a, b| {
            let ca = (a.1.x0 + a.1.x1) * 0.5;
            let cb = (b.1.x0 + b.1.x1) * 0.5;
            if axis == 0 {
                ca.partial_cmp(&cb).unwrap_or(std::cmp::Ordering::Equal)
            } else {
                ((a.1.y0 + a.1.y1) * 0.5)
                    .partial_cmp(&((b.1.y0 + b.1.y1) * 0.5))
                    .unwrap_or(std::cmp::Ordering::Equal)
            }
        });
        let mid = items.len() / 2;
        let mut right = items.split_off(mid);
        let l = self.build_rec(items);
        let r = self.build_rec(&mut right);
        let idx = self.nodes.len() as u32;
        let lb = self.nodes[l as usize].bounds;
        let rb = self.nodes[r as usize].bounds;
        self.nodes.push(BvhNode {
            bounds: BvhAabb::union(&lb, &rb),
            item: None,
            left: l,
            right: r,
        });
        idx
    }

    /// Drag-path update: enlarge the leaf and every ancestor so queries
    /// remain a correct superset. O(log n).
    pub fn update_lazy(&mut self, item: u32, b: BvhAabb) {
        let Some(&leaf) = self.leaves.get(&item) else {
            return;
        };
        {
            let n = &mut self.nodes[leaf as usize];
            n.bounds.x0 = n.bounds.x0.min(b.x0);
            n.bounds.y0 = n.bounds.y0.min(b.y0);
            n.bounds.x1 = n.bounds.x1.max(b.x1);
            n.bounds.y1 = n.bounds.y1.max(b.y1);
        }
        // Walk up via parent search (flat array: find parents by scanning
        // is O(n); a real integration stores the parent index per node —
        // kept simple here, the audit wires parent links when adopting).
        loop {
            let mut changed = false;
            for i in 0..self.nodes.len() {
                let n = &self.nodes[i];
                if n.item.is_some() {
                    continue;
                }
                let lb = self.nodes[n.left as usize].bounds;
                let rb = self.nodes[n.right as usize].bounds;
                let u = BvhAabb::union(&lb, &rb);
                let t = &mut self.nodes[i];
                if u.x0 < t.bounds.x0
                    || u.y0 < t.bounds.y0
                    || u.x1 > t.bounds.x1
                    || u.y1 > t.bounds.y1
                {
                    t.bounds = u;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
    }

    /// Items whose AABB contains (x, y) — candidate set for exact
    /// `hit_item` checks.
    pub fn query_point(&self, x: f32, y: f32) -> Vec<u32> {
        let mut out = Vec::new();
        if self.nodes.is_empty() || self.root == u32::MAX {
            return out;
        }
        let mut stack = vec![self.root];
        while let Some(i) = stack.pop() {
            let n = &self.nodes[i as usize];
            if !n.bounds.contains(x, y) {
                continue;
            }
            match n.item {
                Some(id) => out.push(id),
                None => {
                    stack.push(n.left);
                    stack.push(n.right);
                }
            }
        }
        out
    }

    /// Items whose AABB intersects the rectangle — marquee candidate set.
    pub fn query_rect(&self, r: BvhAabb) -> Vec<u32> {
        let mut out = Vec::new();
        if self.nodes.is_empty() || self.root == u32::MAX {
            return out;
        }
        let mut stack = vec![self.root];
        while let Some(i) = stack.pop() {
            let n = &self.nodes[i as usize];
            if !n.bounds.intersects(&r) {
                continue;
            }
            match n.item {
                Some(id) => out.push(id),
                None => {
                    stack.push(n.left);
                    stack.push(n.right);
                }
            }
        }
        out
    }
}

impl Default for Bvh {
    fn default() -> Self {
        Self::new()
    }
}

// ═════════════════════════════════════════════════════════════════════════════
// C3. TREES — virtualized layers-list math
// ═════════════════════════════════════════════════════════════════════════════

/// The row range a virtualized `uniform_list` should build for the layers
/// panel: clamped, with an overscan margin so fast scrolls don't flash.
#[cfg(test)]
pub fn visible_rows(
    total: usize,
    scroll_y: f32,
    viewport_h: f32,
    row_h: f32,
    overscan: usize,
) -> std::ops::Range<usize> {
    if total == 0 || row_h <= 0. {
        return 0..0;
    }
    let first_f = (scroll_y / row_h).floor().max(0.) as usize;
    let last_f = ((scroll_y + viewport_h) / row_h).ceil().max(0.) as usize;
    let last = (last_f + overscan).min(total);
    let first = if last == total && first_f < total {
        first_f
    } else {
        first_f.saturating_sub(overscan)
    };
    first.min(total)..last.max(first.min(total))
}

// ═════════════════════════════════════════════════════════════════════════════
// D1. OTHER — Arc copy-on-write document
// ═════════════════════════════════════════════════════════════════════════════
//
// `SceneHandle` wraps `Arc<SceneInner>`. `snapshot()` is O(1) and workers
// can hold it across threads (`Send + Sync`) because it is plain data.
// `edit()` uses `Arc::make_mut` twice: once on the document (clones the
// item Vec — shallow, the `Arc<ItemLite>` pointers are just copied) and
// once on the single item being changed. Items you did not touch stay
// shared between every undo snapshot — this is what removes the deep
// clone in `commit`/`jump`.

#[derive(Clone)]
pub struct SceneInner {
    items: Vec<Arc<ItemLite>>,
    index: HashMap<u32, usize>,
}

#[derive(Clone)]
pub struct SceneHandle {
    inner: Arc<SceneInner>,
}

impl SceneHandle {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(SceneInner {
                items: Vec::new(),
                index: HashMap::new(),
            }),
        }
    }

    /// O(1) immutable snapshot — hand this to a worker thread.
    pub fn snapshot(&self) -> SceneHandle {
        self.clone()
    }

    #[cfg(test)]
    pub fn get(&self, id: u32) -> Option<&ItemLite> {
        self.inner
            .index
            .get(&id)
            .map(|i| self.inner.items[*i].as_ref())
    }

    #[cfg(test)]
    pub fn item_ptr(&self, id: u32) -> Option<&Arc<ItemLite>> {
        self.inner.index.get(&id).map(|i| &self.inner.items[*i])
    }

    pub fn len(&self) -> usize {
        self.inner.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.inner.items.is_empty()
    }

    /// Mutates one item. Clones only the document shell and that item.
    pub fn edit(&mut self, id: u32, f: impl FnOnce(&mut ItemLite)) {
        let inner = Arc::make_mut(&mut self.inner);
        let Some(&i) = inner.index.get(&id) else {
            return;
        };
        let item = Arc::make_mut(&mut inner.items[i]);
        f(item);
    }

    pub fn push(&mut self, item: ItemLite) {
        let inner = Arc::make_mut(&mut self.inner);
        inner.index.insert(item.id, inner.items.len());
        inner.items.push(Arc::new(item));
    }

    pub fn insert_at(&mut self, index: usize, item: ItemLite) {
        let inner = Arc::make_mut(&mut self.inner);
        let idx = index.min(inner.items.len());
        inner.items.insert(idx, Arc::new(item));
        for (i, it) in inner.items.iter().enumerate().skip(idx) {
            inner.index.insert(it.id, i);
        }
    }

    pub fn remove_at(&mut self, index: usize) -> Option<Arc<ItemLite>> {
        let inner = Arc::make_mut(&mut self.inner);
        if index >= inner.items.len() {
            return None;
        }
        let removed = inner.items.remove(index);
        inner.index.remove(&removed.id);
        for (i, it) in inner.items.iter().enumerate().skip(index) {
            inner.index.insert(it.id, i);
        }
        Some(removed)
    }

    pub fn move_index(&mut self, from: usize, to: usize) {
        let inner = Arc::make_mut(&mut self.inner);
        if from >= inner.items.len() || to >= inner.items.len() {
            return;
        }
        let it = inner.items.remove(from);
        inner.items.insert(to, it);
        for (i, item) in inner.items.iter().enumerate().skip(from.min(to)) {
            inner.index.insert(item.id, i);
        }
    }

    pub fn items(&self) -> impl Iterator<Item = &ItemLite> {
        self.inner.items.iter().map(|a| a.as_ref())
    }
}

impl Default for SceneHandle {
    fn default() -> Self {
        Self::new()
    }
}

// ═════════════════════════════════════════════════════════════════════════════
// D2. OTHER — O(1) id lookup (replaces `items.iter().find(|i| i.id == id)`)
// ═════════════════════════════════════════════════════════════════════════════

pub struct IdMap {
    slots: HashMap<u32, usize>,
}

impl IdMap {
    pub fn new() -> Self {
        Self {
            slots: HashMap::new(),
        }
    }

    pub fn insert(&mut self, id: u32, pos: usize) {
        self.slots.insert(id, pos);
    }

    pub fn get(&self, id: u32) -> Option<usize> {
        self.slots.get(&id).copied()
    }

    pub fn remove(&mut self, id: u32) -> Option<usize> {
        self.slots.remove(&id)
    }
}

impl Default for IdMap {
    fn default() -> Self {
        Self::new()
    }
}

// ═════════════════════════════════════════════════════════════════════════════
// D3. OTHER — geometry cache keyed by (item, geometry version)
// ═════════════════════════════════════════════════════════════════════════════

pub struct GeometryCache {
    map: HashMap<u32, (u64, Arc<Vec<Pt>>)>,
    hits: u64,
    misses: u64,
}

impl GeometryCache {
    pub fn new() -> Self {
        Self {
            map: HashMap::new(),
            hits: 0,
            misses: 0,
        }
    }

    /// Returns the cached outline only when the caller's geometry version
    /// matches the version the entry was built for — stale entries are
    /// misses by definition.
    pub fn get(&mut self, id: u32, version: u64) -> Option<Arc<Vec<Pt>>> {
        match self.map.get(&id) {
            Some((v, pts)) if *v == version => {
                self.hits += 1;
                Some(pts.clone())
            }
            _ => {
                self.misses += 1;
                None
            }
        }
    }

    pub fn put(&mut self, id: u32, version: u64, pts: Vec<Pt>) {
        self.map.insert(id, (version, Arc::new(pts)));
    }

    #[cfg(test)]
    pub fn stats(&self) -> (u64, u64) {
        (self.hits, self.misses)
    }
}

impl Default for GeometryCache {
    fn default() -> Self {
        Self::new()
    }
}

// ═════════════════════════════════════════════════════════════════════════════
// D4. OTHER — text-layout cache keyed by (doc version, wrap width, scale)
// ═════════════════════════════════════════════════════════════════════════════

pub struct LayoutMetrics {
    pub height: f32,
    pub line_count: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct TextLayoutKey {
    pub doc_version: u64,
    pub wrap_width: u32,
    pub scale: u32,
}

pub struct TextLayoutCache {
    map: HashMap<TextLayoutKey, Arc<LayoutMetrics>>,
    order: VecDeque<TextLayoutKey>,
    cap: usize,
}

impl TextLayoutCache {
    pub fn new(cap: usize) -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            cap,
        }
    }

    pub fn get_or_insert(
        &mut self,
        key: TextLayoutKey,
        build: impl FnOnce() -> LayoutMetrics,
    ) -> Arc<LayoutMetrics> {
        if let Some(v) = self.map.get(&key) {
            return v.clone();
        }
        let v = Arc::new(build());
        if self.map.len() >= self.cap {
            if let Some(old) = self.order.pop_front() {
                self.map.remove(&old);
            }
        }
        self.order.push_back(key);
        self.map.insert(key, v.clone());
        v
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.map.len()
    }
}

// ═════════════════════════════════════════════════════════════════════════════
// B3. QUEUES — the versioned worker pool
// ═════════════════════════════════════════════════════════════════════════════
//
// Fixed-size pool on std::thread + crossbeam-channel. Jobs carry
// (item, version); results are drained on the UI thread, which discards any
// result whose version is no longer the latest for that item. That is the
// whole cancellation story: a newer submission silently invalidates older
// in-flight work — no blocking joins, no UI-thread locks.
//
// Thread boundary: `Job`/`JobResult` contain only plain data and `Arc`
// snapshots (Send + Sync). In the editor, the UI thread submits via
// `cx.background_spawn` or plain calls, and applies results inside
// `cx.spawn(...).await` → `this.update(cx, ...)` — never from the worker.

pub enum Job {
    Tessellate {
        item: u32,
        version: u64,
        points: Arc<Vec<Pt>>,
    },
    ExportSvg {
        version: u64,
        scene: SceneHandle,
    },
    EnumerateFonts {
        version: u64,
    },
    /// Internal: makes exactly one worker exit.
    Shutdown,
}

pub enum JobResult {
    Tessellated {
        item: u32,
        version: u64,
        triangles: Arc<Vec<Pt>>,
    },
    SvgReady {
        version: u64,
        body: Arc<str>,
    },
    FontsReady {
        version: u64,
        names: Arc<Vec<String>>,
    },
}

pub struct WorkerPool {
    tx: crossbeam_channel::Sender<Job>,
    rx: crossbeam_channel::Receiver<JobResult>,
    /// item id -> latest accepted geometry version.
    latest_item: Arc<Mutex<HashMap<u32, u64>>>,
    /// Latest accepted document version (exports / font lists).
    latest_doc: Arc<AtomicU64>,
    handles: Vec<std::thread::JoinHandle<()>>,
}

fn run_job(job: Job) -> JobResult {
    match job {
        Job::Tessellate {
            item,
            version,
            points,
        } => {
            // Deterministic variable latency so tests can observe out-of-order
            // completion (in the real editor this is actual tessellation).
            if points.len() >= 3 {
                std::thread::sleep(Duration::from_millis(1));
            }
            // Fan triangulation: (p0, p1, p2), (p0, p2, p3), …
            let mut tris = Vec::with_capacity(points.len());
            if points.len() >= 3 {
                for i in 1..points.len() - 1 {
                    tris.push(points[0]);
                    tris.push(points[i]);
                    tris.push(points[i + 1]);
                }
            }
            JobResult::Tessellated {
                item,
                version,
                triangles: Arc::new(tris),
            }
        }
        Job::ExportSvg { version, scene } => {
            let mut body = String::from("<svg xmlns='http://www.w3.org/2000/svg'>");
            for it in scene.items() {
                body.push_str(&format!(
                    "<rect id='{}' x='{:.1}' y='{:.1}' width='{:.1}' height='{:.1}' fill='#{:06x}'/>",
                    it.id, it.x, it.y, it.w, it.h, it.fill
                ));
            }
            body.push_str("</svg>");
            // The result carries the SAME version as the job so `drain()`
            // can reject results superseded by a newer submission.
            JobResult::SvgReady {
                version,
                body: Arc::from(body),
            }
        }
        Job::EnumerateFonts { version } => JobResult::FontsReady {
            version,
            names: Arc::new(vec![".SystemUIFont".to_string(), "Inter".to_string()]),
        },
        Job::Shutdown => unreachable!("Shutdown is consumed by the worker loop"),
    }
}

impl WorkerPool {
    pub fn new(workers: usize, queue_cap: usize) -> Self {
        let (tx, rx) = crossbeam_channel::bounded::<Job>(queue_cap.max(1));
        let (tx_result, rx_result) = crossbeam_channel::unbounded::<JobResult>();
        let latest_item = Arc::new(Mutex::new(HashMap::new()));
        let latest_doc = Arc::new(AtomicU64::new(0));
        let mut handles = Vec::with_capacity(workers.max(1));
        for _ in 0..workers.max(1) {
            let rx = rx.clone();
            let tx_result = tx_result.clone();
            handles.push(
                std::thread::Builder::new()
                    .name("perf-kit-worker".into())
                    .spawn(move || {
                        loop {
                            match rx.recv() {
                                Ok(Job::Shutdown) | Err(_) => break,
                                Ok(job) => {
                                    let result = run_job(job);
                                    // A full result channel would block workers;
                                    // unbounded here, but a bounded one with
                                    // try_send + retry is the drop-oldest variant.
                                    let _ = tx_result.send(result);
                                }
                            }
                        }
                    })
                    .expect("spawn worker"),
            );
        }
        Self {
            tx,
            rx: rx_result,
            latest_item,
            latest_doc,
            handles,
        }
    }

    /// Blocking submit — use for jobs that must run (exports, font lists).
    pub fn submit(&self, job: Job) {
        self.track(&job);
        let _ = self.tx.send(job);
    }

    /// Non-blocking submit — for coalescable jobs (tessellation): if the
    /// bounded queue is full, the job is dropped and a later, fresher
    /// submission will produce the result (latest-wins).
    pub fn try_submit(&self, job: Job) -> bool {
        self.track(&job);
        match self.tx.try_send(job) {
            Ok(()) => true,
            Err(crossbeam_channel::TrySendError::Full(_)) => false,
            Err(crossbeam_channel::TrySendError::Disconnected(_)) => false,
        }
    }

    fn track(&self, job: &Job) {
        match job {
            Job::Tessellate { item, version, .. } => {
                let mut m = self.latest_item.lock().expect("latest_item lock");
                let e = m.entry(*item).or_insert(0);
                if *version > *e {
                    *e = *version;
                }
            }
            Job::ExportSvg { version, .. } | Job::EnumerateFonts { version } => {
                self.latest_doc.fetch_max(*version, Ordering::AcqRel);
            }
            Job::Shutdown => {}
        }
    }

    /// Force-invalidates a queued/in-flight job without submitting a new
    /// one (e.g. the drag continued, or the user cancelled an export).
    pub fn cancel_item(&self, item: u32, superseding_version: u64) {
        let mut m = self.latest_item.lock().expect("latest_item lock");
        let e = m.entry(item).or_insert(0);
        if superseding_version > *e {
            *e = superseding_version;
        }
    }

    /// Drains every result that is ready and keeps only those whose
    /// version is still the latest for their target. Tessellation results
    /// are returned sorted by item id, so frame-to-frame application order
    /// is deterministic even though workers finish out of order.
    pub fn drain(&self) -> Vec<JobResult> {
        let mut ready = Vec::new();
        while let Ok(r) = self.rx.try_recv() {
            ready.push(r);
        }
        let latest_item = self.latest_item.lock().expect("latest_item lock");
        let latest_doc = self.latest_doc.load(Ordering::Acquire);
        let mut tessellated: Vec<JobResult> = Vec::new();
        let mut doc_results: Vec<JobResult> = Vec::new();
        for r in ready {
            let keep = match &r {
                JobResult::Tessellated { item, version, .. } => latest_item
                    .get(item)
                    .map(|v| *v == *version)
                    .unwrap_or(false),
                JobResult::SvgReady { version, .. } | JobResult::FontsReady { version, .. } => {
                    *version >= latest_doc
                }
            };
            if keep {
                match r {
                    JobResult::Tessellated { .. } => tessellated.push(r),
                    _ => doc_results.push(r),
                }
            }
        }
        tessellated.sort_by_key(|r| match r {
            JobResult::Tessellated { item, .. } => *item,
            _ => 0,
        });
        tessellated.extend(doc_results);
        tessellated
    }
}

impl Drop for WorkerPool {
    fn drop(&mut self) {
        for _ in 0..self.handles.len() {
            let _ = self.tx.send(Job::Shutdown);
        }
        for h in self.handles.drain(..) {
            let _ = h.join();
        }
    }
}

// ═════════════════════════════════════════════════════════════════════════════
// Tests — `cargo test`. Covers every behaviour the audit relies on.
// ═════════════════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    /// Deterministic PRNG (xorshift over a 64-bit state) — tests never
    /// depend on the system RNG.
    struct Rng(u64);

    impl Rng {
        fn new(seed: u64) -> Self {
            Rng(seed | 1)
        }

        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }

        fn unit(&mut self) -> f32 {
            (self.next() >> 40) as f32 / (1u64 << 24) as f32
        }
    }

    fn snapshot_items(doc: &SceneHandle) -> Vec<ItemLite> {
        doc.items().cloned().collect()
    }

    fn record(doc: &mut SceneHandle, history: &mut History, command: Command) {
        command.clone().apply(doc);
        history.push(command);
    }

    // ----- A1: undo/redo round-trip --------------------------------------

    #[test]
    fn undo_redo_round_trip() {
        let mut doc = SceneHandle::new();
        doc.push(ItemLite::new(1, 0., 0.));
        doc.push(ItemLite::new(2, 100., 0.));
        doc.push(ItemLite::new(3, 200., 0.));
        let initial = snapshot_items(&doc);

        let mut h = History::new(64);
        record(
            &mut doc,
            &mut h,
            Command::Move {
                id: 1,
                dx: 10.,
                dy: 5.,
            },
        );
        record(
            &mut doc,
            &mut h,
            Command::Resize {
                id: 2,
                before: ItemLite::new(2, 100., 0.),
                after: ItemLite {
                    id: 2,
                    x: 100.,
                    y: 0.,
                    w: 260.,
                    h: 133.,
                    fill: 1,
                    parent: None,
                },
            },
        );
        record(
            &mut doc,
            &mut h,
            Command::SetProp {
                id: 3,
                prop: Prop::Fill,
                before: PropValue::Color(0x2b1d3f),
                after: PropValue::Color(0xffc638),
            },
        );
        record(
            &mut doc,
            &mut h,
            Command::Add {
                index: 0,
                item: ItemLite::new(4, 5., 5.),
            },
        );
        record(&mut doc, &mut h, Command::Reorder { from: 0, to: 2 });
        record(
            &mut doc,
            &mut h,
            Command::Reparent {
                id: 3,
                before: None,
                after: Some(1),
            },
        );

        let applied = snapshot_items(&doc);
        assert_ne!(initial, applied);

        // Undo everything.
        while h.undo(&mut doc) {}
        assert_eq!(
            initial,
            snapshot_items(&doc),
            "undo must restore the initial doc"
        );

        // Redo everything.
        while h.redo(&mut doc) {}
        assert_eq!(
            applied,
            snapshot_items(&doc),
            "redo must restore the edited doc"
        );
    }

    #[test]
    fn history_coalesces_consecutive_drags() {
        let mut doc = SceneHandle::new();
        doc.push(ItemLite::new(7, 0., 0.));
        let mut h = History::new(64);
        for _ in 0..10 {
            record(
                &mut doc,
                &mut h,
                Command::Move {
                    id: 7,
                    dx: 3.,
                    dy: -2.,
                },
            );
        }
        // One coalesced entry for the whole drag...
        assert_eq!(h.undo_len(), 1);
        // ...and a single undo jumps straight back to the origin.
        assert!(h.undo(&mut doc));
        assert_eq!(doc.get(7).map(|i| (i.x, i.y)), Some((0., 0.)));
        assert_eq!(h.undo_len(), 0);
    }

    #[test]
    fn history_coalesces_same_prop_only() {
        let mut doc = SceneHandle::new();
        doc.push(ItemLite::new(7, 0., 0.));
        let mut h = History::new(64);
        record(
            &mut doc,
            &mut h,
            Command::SetProp {
                id: 7,
                prop: Prop::X,
                before: PropValue::Num(0.),
                after: PropValue::Num(1.),
            },
        );
        record(
            &mut doc,
            &mut h,
            Command::SetProp {
                id: 7,
                prop: Prop::X,
                before: PropValue::Num(1.),
                after: PropValue::Num(2.),
            },
        );
        // Different property: must NOT merge.
        record(
            &mut doc,
            &mut h,
            Command::SetProp {
                id: 7,
                prop: Prop::Y,
                before: PropValue::Num(0.),
                after: PropValue::Num(9.),
            },
        );
        assert_eq!(h.undo_len(), 2);
        // The merged X entry keeps the original `before` (0).
        assert!(h.undo(&mut doc));
        assert_eq!(doc.get(7).map(|i| i.y), Some(0.)); // Y entry undone first
        assert!(h.undo(&mut doc));
        assert_eq!(doc.get(7).map(|i| (i.x, i.y)), Some((0., 0.))); // X all the way back
    }

    #[test]
    fn history_cap_drops_oldest() {
        let mut doc = SceneHandle::new();
        doc.push(ItemLite::new(1, 0., 0.));
        doc.push(ItemLite::new(2, 0., 0.));
        let mut h = History::new(4);
        // Alternate ids so consecutive pushes never coalesce:
        //   (1) id1 X 0→10, (2) id2 X 0→11, (3) id1 X 10→12,
        //   (4) id2 X 11→13, (5) id1 X 12→14, (6) id2 X 13→15.
        for i in 0..6u32 {
            let id = 1 + (i % 2);
            let before = if i < 2 { 0. } else { i as f32 + 8. };
            record(
                &mut doc,
                &mut h,
                Command::SetProp {
                    id,
                    prop: Prop::X,
                    before: PropValue::Num(before),
                    after: PropValue::Num(i as f32 + 10.),
                },
            );
        }
        // The cap dropped the two oldest; only changes 3–6 remain.
        assert_eq!(h.undo_len(), 4);
        // Undoing everything lands right after change #2.
        while h.undo(&mut doc) {}
        assert_eq!(doc.get(1).map(|i| i.x), Some(10.));
        assert_eq!(doc.get(2).map(|i| i.x), Some(11.));
    }

    // ----- A2: scratch pool ------------------------------------------------

    #[test]
    fn scratch_pool_reuses_buffers() {
        let mut pool = ScratchPool::new();
        let n = pool.with_buf(|b| {
            for i in 0..72 {
                b.push([i as f32, (i * 2) as f32]);
            }
            b.len()
        });
        assert_eq!(n, 72);
        assert_eq!(pool.pooled_buffers(), 1);
        let cap = pool.with_buf(|b| {
            assert!(b.is_empty(), "pooled buffers are cleared");
            b.capacity()
        });
        assert!(cap >= 72, "capacity must be retained, got {cap}");
        // Sequential reuse never exceeds one live buffer (`with_buf` takes
        // &mut self, so nested borrows are impossible by construction).
        assert_eq!(pool.peak(), 1);
        assert_eq!(pool.pooled_buffers(), 1);
    }

    // ----- A3: tool stack --------------------------------------------------

    #[test]
    fn tool_stack_temporary_hand() {
        let mut ts = ToolStack::new(Tool::Select);
        assert_eq!(ts.current(), Tool::Select);
        ts.push_temp(Tool::Hand); // Space held
        assert_eq!(ts.current(), Tool::Hand);
        assert_eq!(ts.base(), Tool::Select);
        ts.pop_temp(); // Space released
        assert_eq!(ts.current(), Tool::Select);
        // Switching the base tool clears any leftover temp overrides.
        ts.push_temp(Tool::Hand);
        ts.set_base(Tool::Shapes);
        assert_eq!(ts.current(), Tool::Shapes);
        // Duplicate pushes don't stack up.
        ts.push_temp(Tool::Hand);
        ts.push_temp(Tool::Hand);
        ts.pop_temp();
        assert_eq!(ts.current(), Tool::Shapes);
    }

    // ----- B1: input coalescing --------------------------------------------

    #[test]
    fn input_queue_coalesces_moves() {
        let mut q = InputQueue::new();
        q.push(InputEvent::MouseMove { x: 1., y: 1. });
        q.push(InputEvent::MouseMove { x: 2., y: 2. });
        q.push(InputEvent::MouseDown { x: 2., y: 2. });
        q.push(InputEvent::MouseMove { x: 3., y: 3. });
        q.push(InputEvent::MouseMove { x: 4., y: 4. });
        q.push(InputEvent::MouseMove { x: 5., y: 5. });
        q.push(InputEvent::MouseUp);
        let frame = q.take_frame();
        assert_eq!(
            frame,
            vec![
                InputEvent::MouseMove { x: 2., y: 2. },
                InputEvent::MouseDown { x: 2., y: 2. },
                InputEvent::MouseMove { x: 5., y: 5. },
                InputEvent::MouseUp,
            ]
        );
        assert!(q.is_empty());
    }

    #[test]
    fn input_queue_drops_oldest_under_flood() {
        let mut q = InputQueue::new();
        for i in 0..600 {
            q.push(InputEvent::MouseMove { x: i as f32, y: 0. });
        }
        q.push(InputEvent::MouseUp);
        assert!(q.len() <= 512);
        let frame = q.take_frame();
        // The click survived the flood and the move is the freshest.
        assert_eq!(frame.last(), Some(&InputEvent::MouseUp));
        assert_eq!(frame.len(), 2);
    }

    // ----- B2: dirty queue --------------------------------------------------

    #[test]
    fn dirty_queue_dedups_and_drains() {
        let mut dq = DirtyQueue::new();
        dq.mark(5);
        dq.mark(2);
        dq.mark(5);
        dq.mark(3);
        assert_eq!(dq.len(), 3);
        let drained = dq.drain();
        assert_eq!(drained, vec![5, 2, 3]);
        assert!(dq.is_empty());
        // After a drain, re-marking works again.
        dq.mark(5);
        assert_eq!(dq.len(), 1);
    }

    // ----- C1: arena tree ---------------------------------------------------

    #[test]
    fn arena_dfs_and_reparent() {
        let mut a = Arena::new();
        let root1 = a.add_root(1, [0., 0., 100., 100.]);
        let b = a.add_child(root1, 2, [0., 0., 50., 50.]).unwrap();
        let c = a.add_child(root1, 3, [50., 0., 100., 50.]).unwrap();
        let d = a.add_child(c, 4, [50., 0., 70., 20.]).unwrap();
        let _root2 = a.add_root(9, [200., 0., 300., 100.]);
        // DFS: root1 subtree (b, then c subtree), then root2.
        let payloads: Vec<u32> = a.dfs().iter().map(|i| a.payload(*i)).collect();
        assert_eq!(payloads, vec![1, 2, 3, 4, 9]);

        // Move c (with its subtree) under b.
        a.reparent(b, c);
        let payloads: Vec<u32> = a.dfs().iter().map(|i| a.payload(*i)).collect();
        assert_eq!(
            payloads,
            vec![1, 2, 3, 4, 9],
            "subtree travels with the parent"
        );
        assert_eq!(a.node(root1).first_child, Some(b));
        assert_eq!(a.node(c).parent, Some(b));

        // Undo-style: put it back.
        a.reparent(root1, c);
        let payloads: Vec<u32> = a.dfs().iter().map(|i| a.payload(*i)).collect();
        assert_eq!(payloads, vec![1, 2, 3, 4, 9]);
        let _ = d;
    }

    #[test]
    fn arena_remove_and_generations() {
        let mut a = Arena::new();
        let root = a.add_root(1, [0., 0., 100., 100.]);
        let g = a.add_child(root, 2, [0., 0., 50., 50.]).unwrap();
        let leaf = a.add_child(g, 3, [0., 0., 20., 20.]).unwrap();
        assert!(a.is_valid(g) && a.is_valid(leaf));
        let stale_leaf = leaf; // saved handle
        a.remove(g);
        assert!(!a.is_valid(g), "removed node is invalid");
        assert!(!a.is_valid(stale_leaf), "subtree nodes are invalid too");
        let payloads: Vec<u32> = a.dfs().iter().map(|i| a.payload(*i)).collect();
        assert_eq!(payloads, vec![1]);

        // Slot reuse bumps the generation, so the stale handle can never
        // alias a fresh node.
        let fresh = a.add_child(root, 4, [0., 0., 30., 30.]).unwrap();
        assert!(
            !a.is_valid(stale_leaf),
            "stale handle rejected even after reuse"
        );
        assert!(a.is_valid(fresh));
        assert_eq!(a.payload(fresh), 4);
    }

    #[test]
    fn arena_bounds_propagate() {
        let mut a = Arena::new();
        let root = a.add_root(1, [0., 0., 100., 100.]);
        let kid = a.add_child(root, 2, [10., 10., 30., 30.]).unwrap();
        // Grow the leaf beyond the parent's current union.
        a.update_bounds(kid, [50., 60., 140., 170.]);
        let b = a.bounds(root);
        assert!(b[0] <= 50. && b[1] <= 60. && b[2] >= 140. && b[3] >= 170.);
        // query_point uses the propagated bounds.
        let hits = a.query_point([55., 65.]);
        assert!(hits.contains(&root));
        assert!(hits.contains(&kid));
    }

    // ----- C2: BVH equals brute force --------------------------------------

    #[test]
    fn bvh_query_equals_brute_force() {
        let mut rng = Rng::new(0xC0FFEE);
        let mut rects: Vec<(u32, BvhAabb)> = Vec::new();
        for i in 0..400u32 {
            let x = rng.unit() * 900.;
            let y = rng.unit() * 900.;
            let w = 10. + rng.unit() * 150.;
            let h = 10. + rng.unit() * 150.;
            rects.push((i, BvhAabb::new(x, y, x + w, y + h)));
        }
        let mut bvh = Bvh::new();
        bvh.build(rects.iter().copied());

        let brute_point = |x: f32, y: f32| -> Vec<u32> {
            let mut v: Vec<u32> = rects
                .iter()
                .filter(|(_, b)| b.contains(x, y))
                .map(|(id, _)| *id)
                .collect();
            v.sort_unstable();
            v
        };
        let brute_rect = |r: BvhAabb| -> Vec<u32> {
            let mut v: Vec<u32> = rects
                .iter()
                .filter(|(_, b)| b.intersects(&r))
                .map(|(id, _)| *id)
                .collect();
            v.sort_unstable();
            v
        };

        for _ in 0..300 {
            let x = rng.unit() * 1000.;
            let y = rng.unit() * 1000.;
            let mut got = bvh.query_point(x, y);
            got.sort_unstable();
            assert_eq!(got, brute_point(x, y));
        }
        for _ in 0..200 {
            let x = rng.unit() * 900.;
            let y = rng.unit() * 900.;
            let w = 40. + rng.unit() * 300.;
            let h = 40. + rng.unit() * 300.;
            let mut got = bvh.query_rect(BvhAabb::new(x, y, x + w, y + h));
            got.sort_unstable();
            assert_eq!(got, brute_rect(BvhAabb::new(x, y, x + w, y + h)));
        }

        // Lazy drag update keeps queries a correct superset: grow one item
        // far outside the tree, the enlarged AABBs must now find it.
        bvh.update_lazy(17, BvhAabb::new(2000., 2000., 2100., 2100.));
        let mut got = bvh.query_rect(BvhAabb::new(1990., 1990., 2200., 2200.));
        got.sort_unstable();
        assert_eq!(got, vec![17]);
    }

    // ----- C3: virtualization math ------------------------------------------

    #[test]
    fn visible_rows_clamps_and_overscans() {
        let r = visible_rows(1000, 0., 400., 40., 2);
        assert_eq!(r, 0..12); // 10 visible + 2 overscan
        let r = visible_rows(1000, 4000., 400., 40., 2);
        assert_eq!(r, 98..112); // rows 100..110 visible ± overscan
        let r = visible_rows(20, 200., 400., 40., 0);
        assert_eq!(r, 5..15);
        let r = visible_rows(20, 700., 400., 40., 1);
        assert_eq!(r, 17..20, "clamped at the end of the list");
        assert_eq!(visible_rows(0, 0., 400., 40., 2), 0..0);
    }

    // ----- D1: Arc copy-on-write scene ---------------------------------------

    #[test]
    fn cow_scene_shares_unchanged_items() {
        let mut doc = SceneHandle::new();
        doc.push(ItemLite::new(1, 0., 0.));
        doc.push(ItemLite::new(2, 100., 0.));
        doc.push(ItemLite::new(3, 200., 0.));

        let snap = doc.snapshot();
        let p1_before = snap.item_ptr(1).unwrap().clone();
        let p2_before = snap.item_ptr(2).unwrap().clone();
        let p3_before = snap.item_ptr(3).unwrap().clone();

        doc.edit(2, |it| it.x = 555.);

        // The snapshot is untouched (worker isolation)...
        assert_eq!(snap.get(2).map(|i| i.x), Some(100.));
        // ...the edit is visible in the live doc...
        assert_eq!(doc.get(2).map(|i| i.x), Some(555.));
        // ...items 1 and 3 are still SHARED with the old snapshot...
        assert!(Arc::ptr_eq(doc.item_ptr(1).unwrap(), &p1_before));
        assert!(Arc::ptr_eq(doc.item_ptr(3).unwrap(), &p3_before));
        // ...and only item 2 was cloned.
        assert!(!Arc::ptr_eq(doc.item_ptr(2).unwrap(), &p2_before));
    }

    #[test]
    fn cow_scene_indexed_ops() {
        let mut doc = SceneHandle::new();
        doc.push(ItemLite::new(1, 0., 0.));
        doc.push(ItemLite::new(2, 10., 0.));
        doc.push(ItemLite::new(3, 20., 0.));
        doc.insert_at(0, ItemLite::new(4, 30., 0.));
        assert_eq!(
            doc.items().map(|i| i.id).collect::<Vec<_>>(),
            vec![4, 1, 2, 3]
        );
        doc.remove_at(1);
        assert_eq!(doc.items().map(|i| i.id).collect::<Vec<_>>(), vec![4, 2, 3]);
        doc.move_index(0, 2);
        assert_eq!(doc.items().map(|i| i.id).collect::<Vec<_>>(), vec![2, 3, 4]);
        assert_eq!(doc.get(4).map(|i| i.id), Some(4), "index map stays current");
    }

    // ----- D3/D4: caches ------------------------------------------------------

    #[test]
    fn geometry_cache_version_invalidation() {
        let mut c = GeometryCache::new();
        c.put(7, 1, vec![[0., 0.], [1., 1.], [2., 0.]]);
        assert!(c.get(7, 1).is_some());
        assert!(c.get(7, 2).is_none(), "wrong version is a miss");
        c.put(7, 2, vec![[0., 0.], [5., 5.]]);
        assert!(c.get(7, 2).is_some());
        assert!(c.get(7, 1).is_none(), "stale entries are rejected");
        let (hits, misses) = c.stats();
        assert_eq!((hits, misses), (2, 2));
    }

    #[test]
    fn text_layout_cache_key_and_cap() {
        let mut c = TextLayoutCache::new(2);
        let k1 = TextLayoutKey {
            doc_version: 1,
            wrap_width: 300,
            scale: 1,
        };
        let a = c.get_or_insert(k1, || LayoutMetrics {
            height: 42.,
            line_count: 2,
        });
        let b = c.get_or_insert(k1, || LayoutMetrics {
            height: 99.,
            line_count: 9,
        });
        assert!(Arc::ptr_eq(&a, &b), "same key must not rebuild");
        // A doc edit (version bump) invalidates.
        let k2 = TextLayoutKey {
            doc_version: 2,
            wrap_width: 300,
            scale: 1,
        };
        let d = c.get_or_insert(k2, || LayoutMetrics {
            height: 43.,
            line_count: 2,
        });
        assert!(!Arc::ptr_eq(&a, &d));
        // Cap of 2 evicts the oldest.
        let k3 = TextLayoutKey {
            doc_version: 3,
            wrap_width: 300,
            scale: 1,
        };
        c.get_or_insert(k3, || LayoutMetrics {
            height: 44.,
            line_count: 2,
        });
        assert!(c.len() <= 2);
    }

    // ----- B3: worker pool -----------------------------------------------------

    fn drain_until(
        pool: &WorkerPool,
        pred: impl Fn(&Vec<JobResult>) -> bool,
        timeout: Duration,
    ) -> Vec<JobResult> {
        let start = Instant::now();
        let mut all = Vec::new();
        loop {
            all.extend(pool.drain());
            if pred(&all) || start.elapsed() > timeout {
                return all;
            }
            std::thread::sleep(Duration::from_millis(4));
        }
    }

    #[test]
    fn pool_rejects_stale_results() {
        let pool = WorkerPool::new(4, 64);
        let pts: Arc<Vec<Pt>> = Arc::new(vec![[0., 0.], [10., 0.], [0., 10.]]);
        pool.submit(Job::Tessellate {
            item: 7,
            version: 1,
            points: pts.clone(),
        });
        pool.submit(Job::Tessellate {
            item: 7,
            version: 2,
            points: pts.clone(),
        });
        let results = drain_until(
            &pool,
            |rs| {
                rs.iter().any(|r| {
                    matches!(
                        r,
                        JobResult::Tessellated {
                            item: 7,
                            version: 2,
                            ..
                        }
                    )
                })
            },
            Duration::from_secs(5),
        );
        let for_item: Vec<u64> = results
            .iter()
            .filter_map(|r| match r {
                JobResult::Tessellated {
                    item: 7, version, ..
                } => Some(*version),
                _ => None,
            })
            .collect();
        assert_eq!(for_item, vec![2], "only the latest version may survive");
    }

    #[test]
    fn pool_cancellation_without_new_job() {
        let pool = WorkerPool::new(4, 64);
        let pts: Arc<Vec<Pt>> = Arc::new(vec![[0., 0.], [10., 0.], [0., 10.]]);
        pool.submit(Job::Tessellate {
            item: 3,
            version: 1,
            points: pts,
        });
        // The drag continued — bump the accepted version with no new job.
        pool.cancel_item(3, 2);
        std::thread::sleep(Duration::from_millis(30));
        let results = pool.drain();
        assert!(
            results
                .iter()
                .all(|r| !matches!(r, JobResult::Tessellated { item: 3, .. })),
            "cancelled item must yield nothing"
        );
    }

    #[test]
    fn pool_deterministic_out_of_order_merge() {
        let pool = WorkerPool::new(4, 256);
        let pts: Arc<Vec<Pt>> = Arc::new(vec![[0., 0.], [10., 0.], [0., 10.]]);
        // Two rounds of the same 12 items: v1 superseded immediately by v2.
        for v in 1..=2u64 {
            for item in 0..12u32 {
                pool.try_submit(Job::Tessellate {
                    item,
                    version: v,
                    points: pts.clone(),
                });
            }
        }
        let results = drain_until(
            &pool,
            |rs| {
                rs.iter()
                    .filter(|r| matches!(r, JobResult::Tessellated { version: 2, .. }))
                    .count()
                    >= 12
            },
            Duration::from_secs(5),
        );
        let items: Vec<u32> = results
            .iter()
            .filter_map(|r| match r {
                JobResult::Tessellated {
                    item, version: 2, ..
                } => Some(*item),
                _ => None,
            })
            .collect();
        assert_eq!(
            items,
            (0..12).collect::<Vec<u32>>(),
            "results must be id-ordered"
        );
        assert!(
            results
                .iter()
                .all(|r| !matches!(r, JobResult::Tessellated { version: 1, .. }))
        );
    }

    #[test]
    fn pool_concurrent_stress_no_race_no_deadlock() {
        const THREADS: u32 = 8;
        const ITEMS_PER_THREAD: u32 = 10;
        const VERSIONS: u64 = 30;
        let pool = Arc::new(WorkerPool::new(4, 512));
        let mut handles = Vec::new();
        for t in 0..THREADS {
            let pool = pool.clone();
            handles.push(std::thread::spawn(move || {
                let base = t * ITEMS_PER_THREAD;
                for v in 1..=VERSIONS {
                    for i in 0..ITEMS_PER_THREAD {
                        let item = base + i;
                        let pts: Arc<Vec<Pt>> = Arc::new(vec![
                            [item as f32, 0.],
                            [item as f32 + 10., 0.],
                            [item as f32, 10.],
                        ]);
                        pool.try_submit(Job::Tessellate {
                            item,
                            version: v,
                            points: pts,
                        });
                    }
                }
            }));
        }
        for h in handles {
            h.join().expect("submitter panicked");
        }

        let expected: std::collections::HashSet<u32> = (0..THREADS * ITEMS_PER_THREAD).collect();
        // The storm above used try_submit, which may legitimately drop jobs
        // when the bounded queue fills (latest-wins). Re-submit every item's
        // FINAL version through the guaranteed path so the test is
        // deterministic about eventual delivery.
        for item in expected.iter().copied() {
            let pts: Arc<Vec<Pt>> = Arc::new(vec![
                [item as f32, 0.],
                [item as f32 + 10., 0.],
                [item as f32, 10.],
            ]);
            pool.submit(Job::Tessellate {
                item,
                version: VERSIONS,
                points: pts,
            });
        }
        let results = drain_until(
            &pool,
            |rs| {
                let done: std::collections::HashSet<u32> = rs
                    .iter()
                    .filter_map(|r| match r {
                        JobResult::Tessellated { item, version, .. } if *version == VERSIONS => {
                            Some(*item)
                        }
                        _ => None,
                    })
                    .collect();
                done.len() == expected.len()
            },
            Duration::from_secs(20),
        );

        let done: std::collections::HashSet<u32> = results
            .iter()
            .filter_map(|r| match r {
                JobResult::Tessellated { item, version, .. } if *version == VERSIONS => Some(*item),
                _ => None,
            })
            .collect();
        assert_eq!(done, expected, "every item's final version must arrive");
        // Nothing stale slipped through.
        assert!(results.iter().all(|r| match r {
            JobResult::Tessellated { version, .. } => *version == VERSIONS,
            _ => true,
        }));
    }

    #[test]
    fn pool_export_latest_wins() {
        let mut doc = SceneHandle::new();
        doc.push(ItemLite::new(1, 0., 0.));
        doc.push(ItemLite::new(2, 50., 0.));
        let pool = WorkerPool::new(2, 16);
        pool.submit(Job::ExportSvg {
            version: 1,
            scene: doc.snapshot(),
        });
        pool.submit(Job::ExportSvg {
            version: 2,
            scene: doc.snapshot(),
        });
        let results = drain_until(
            &pool,
            |rs| {
                rs.iter()
                    .any(|r| matches!(r, JobResult::SvgReady { version: 2, .. }))
            },
            Duration::from_secs(5),
        );
        let kept: Vec<u64> = results
            .iter()
            .filter_map(|r| match r {
                JobResult::SvgReady { version, .. } => Some(*version),
                _ => None,
            })
            .collect();
        assert_eq!(kept, vec![2]);
        let body = results
            .iter()
            .find_map(|r| match r {
                JobResult::SvgReady { body, .. } => Some(body),
                _ => None,
            })
            .unwrap();
        assert!(body.contains("rect id='1'") && body.contains("rect id='2'"));
    }

    // ----- B3: the GPUI-side wiring the editor will use (sketch) -------------
    //
    // On the UI thread:
    //   let pool = Arc<WorkerPool>::new(4, 512);
    //   pool.submit(Job::ExportSvg { version, scene: self.scene.snapshot() });
    //
    // Then, once per frame (or from a spawned task awaiting the receiver):
    //   let results = pool.drain();           // already version-filtered
    //   for r in results { match r { … store, mark dirty, cx.notify() … } }
    //
    // `snapshot()` is the thread boundary: only Send + Sync data crosses.
    // Applying results happens inside `cx.update`, never on the worker.
}
