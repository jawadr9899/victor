use crate::perf_kit::{
    Arena, Bvh, BvhAabb, Command, DirtyQueue, GeometryCache, History, IdMap, InputEvent,
    InputQueue, ItemLite, Job, JobResult, LayoutMetrics, Prop, PropValue, Pt, SceneHandle,
    ScratchPool, TextLayoutCache, TextLayoutKey, Tool, ToolStack, WorkerPool, aabb,
};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// The editor-facing input for rebuilding the performance scene. `ItemLite` is
/// the compact COW model; the explicit bounds preserve rotated/irregular shape
/// bounds that cannot be represented by the lite rectangle alone.
#[derive(Clone, Debug)]
pub(crate) struct SceneEntry {
    pub item: ItemLite,
    pub bounds: BvhAabb,
    pub visible: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct GeometryFingerprint {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    fill: u32,
    parent: Option<u32>,
    bounds: [f32; 4],
}

/// Runtime-owned acceleration and scheduling state.
///
/// `Editor` remains the authoritative rich document. This object owns only
/// compact mirrors, indices, caches and jobs, so the performance layer can be
/// rebuilt or discarded without changing persistence or UI semantics.
pub(crate) struct PerfRuntime {
    scene: SceneHandle,
    ids: IdMap,
    history: History,
    scratch: RefCell<ScratchPool>,
    tools: ToolStack,
    input: InputQueue,
    dirty: DirtyQueue,
    arena: Arena,
    arena_nodes: HashMap<u32, crate::perf_kit::NodeId>,
    bvh: Bvh,
    geometry: RefCell<GeometryCache>,
    text_layout: RefCell<TextLayoutCache>,
    workers: WorkerPool,
    versions: HashMap<u32, u64>,
    fingerprints: HashMap<u32, GeometryFingerprint>,
    triangles: HashMap<u32, Arc<Vec<Pt>>>,
    font_probe: Option<Arc<Vec<String>>>,
    export_preview: Option<Arc<str>>,
    doc_version: u64,
}

impl PerfRuntime {
    pub(crate) fn new() -> Self {
        Self {
            scene: SceneHandle::new(),
            ids: IdMap::new(),
            history: History::new(4096),
            scratch: RefCell::new(ScratchPool::new()),
            tools: ToolStack::new(Tool::Select),
            input: InputQueue::new(),
            dirty: DirtyQueue::new(),
            arena: Arena::new(),
            arena_nodes: HashMap::new(),
            bvh: Bvh::new(),
            geometry: RefCell::new(GeometryCache::new()),
            text_layout: RefCell::new(TextLayoutCache::new(256)),
            workers: WorkerPool::new(2, 128),
            versions: HashMap::new(),
            fingerprints: HashMap::new(),
            triangles: HashMap::new(),
            font_probe: None,
            export_preview: None,
            doc_version: 0,
        }
    }

    /// Rebuilds all compact indices from the authoritative document.
    pub(crate) fn rebuild(&mut self, entries: &[SceneEntry]) {
        self.doc_version = self.doc_version.wrapping_add(1);

        let mut scene = SceneHandle::new();
        let mut ids = IdMap::new();
        let mut current_fingerprints = HashMap::with_capacity(entries.len());
        for (index, entry) in entries.iter().enumerate() {
            scene.push(entry.item.clone());
            ids.insert(entry.item.id, index);
            let compact = aabb(&entry.item);
            current_fingerprints.insert(
                entry.item.id,
                GeometryFingerprint {
                    x: entry.item.x,
                    y: entry.item.y,
                    w: entry.item.w,
                    h: entry.item.h,
                    fill: entry.item.fill,
                    parent: entry.item.parent,
                    bounds: [
                        entry.bounds.x0.min(compact[0]),
                        entry.bounds.y0.min(compact[1]),
                        entry.bounds.x1.max(compact[2]),
                        entry.bounds.y1.max(compact[3]),
                    ],
                },
            );
        }

        let mut arena = Arena::new();
        let mut nodes = HashMap::with_capacity(entries.len());
        let entry_ids: HashSet<u32> = entries.iter().map(|entry| entry.item.id).collect();

        for entry in entries {
            if entry.item.parent.is_none()
                || !entry_ids.contains(&entry.item.parent.unwrap_or_default())
            {
                nodes.insert(
                    entry.item.id,
                    arena.add_root(
                        entry.item.id,
                        [
                            entry.bounds.x0,
                            entry.bounds.y0,
                            entry.bounds.x1,
                            entry.bounds.y1,
                        ],
                    ),
                );
            }
        }

        // Parent links may appear after children in the serialized document.
        // Resolve them in passes while degrading invalid parents to roots.
        loop {
            let mut linked = false;
            for entry in entries {
                if nodes.contains_key(&entry.item.id) {
                    continue;
                }
                let Some(parent) = entry.item.parent.and_then(|id| nodes.get(&id).copied()) else {
                    continue;
                };
                if let Some(node) = arena.add_child(
                    parent,
                    entry.item.id,
                    [
                        entry.bounds.x0,
                        entry.bounds.y0,
                        entry.bounds.x1,
                        entry.bounds.y1,
                    ],
                ) {
                    nodes.insert(entry.item.id, node);
                    linked = true;
                }
            }
            if !linked {
                break;
            }
        }

        // A malformed cycle cannot be attached by the arena pass. Keep those
        // items queryable by promoting them to roots rather than dropping them.
        for entry in entries {
            if !nodes.contains_key(&entry.item.id) {
                nodes.insert(
                    entry.item.id,
                    arena.add_root(
                        entry.item.id,
                        [
                            entry.bounds.x0,
                            entry.bounds.y0,
                            entry.bounds.x1,
                            entry.bounds.y1,
                        ],
                    ),
                );
            }
        }

        let mut bvh = Bvh::new();
        bvh.build(entries.iter().filter(|entry| entry.visible).map(|entry| {
            (
                entry.item.id,
                BvhAabb::new(
                    entry.bounds.x0,
                    entry.bounds.y0,
                    entry.bounds.x1,
                    entry.bounds.y1,
                ),
            )
        }));

        debug_assert_eq!(scene.len(), entries.len());
        debug_assert_eq!(scene.is_empty(), entries.is_empty());
        self.scene = scene;
        self.ids = ids;
        self.arena = arena;
        self.arena_nodes = nodes;
        self.bvh = bvh;
        for (id, fingerprint) in &current_fingerprints {
            let changed = self.fingerprints.get(id) != Some(fingerprint);
            let version = self.versions.entry(*id).or_insert(1);
            if changed {
                *version = version.saturating_add(1);
            }
        }
        self.versions
            .retain(|id, _| current_fingerprints.contains_key(id));
        self.fingerprints = current_fingerprints;
    }

    /// Records a compact command stream alongside the full-document snapshot.
    /// The rich document remains authoritative, while this history lets the
    /// performance mirror support cheap undo/redo and coalesced drag commands.
    pub(crate) fn record_transition(&mut self, before: &[ItemLite], after: &[ItemLite]) {
        let before_by_id: HashMap<u32, (usize, &ItemLite)> = before
            .iter()
            .enumerate()
            .map(|(index, item)| (item.id, (index, item)))
            .collect();
        let after_by_id: HashMap<u32, (usize, &ItemLite)> = after
            .iter()
            .enumerate()
            .map(|(index, item)| (item.id, (index, item)))
            .collect();

        for (index, item) in after.iter().enumerate() {
            let Some((before_index, old)) = before_by_id.get(&item.id).copied() else {
                self.history.push(Command::Add {
                    index,
                    item: item.clone(),
                });
                continue;
            };
            let position_changed = old.x != item.x || old.y != item.y;
            let size_changed = old.w != item.w || old.h != item.h;
            if position_changed && size_changed {
                self.history.push(Command::Resize {
                    id: item.id,
                    before: old.clone(),
                    after: item.clone(),
                });
            } else if old.x != item.x && old.y != item.y {
                self.history.push(Command::Move {
                    id: item.id,
                    dx: item.x - old.x,
                    dy: item.y - old.y,
                });
            } else if old.x != item.x {
                self.history.push(Command::SetProp {
                    id: item.id,
                    prop: Prop::X,
                    before: PropValue::Num(old.x),
                    after: PropValue::Num(item.x),
                });
            } else if old.y != item.y {
                self.history.push(Command::SetProp {
                    id: item.id,
                    prop: Prop::Y,
                    before: PropValue::Num(old.y),
                    after: PropValue::Num(item.y),
                });
            }
            if !position_changed && old.w != item.w {
                self.history.push(Command::SetProp {
                    id: item.id,
                    prop: Prop::W,
                    before: PropValue::Num(old.w),
                    after: PropValue::Num(item.w),
                });
            }
            if !position_changed && old.h != item.h {
                self.history.push(Command::SetProp {
                    id: item.id,
                    prop: Prop::H,
                    before: PropValue::Num(old.h),
                    after: PropValue::Num(item.h),
                });
            }
            if old.fill != item.fill {
                self.history.push(Command::SetProp {
                    id: item.id,
                    prop: Prop::Fill,
                    before: PropValue::Color(old.fill),
                    after: PropValue::Color(item.fill),
                });
            }
            if old.parent != item.parent {
                self.history.push(Command::Reparent {
                    id: item.id,
                    before: old.parent,
                    after: item.parent,
                });
                if let Some(node) = self.arena_nodes.get(&item.id).copied() {
                    if let Some(parent) = item
                        .parent
                        .and_then(|parent_id| self.arena_nodes.get(&parent_id).copied())
                    {
                        self.arena.reparent(parent, node);
                    } else {
                        self.arena.insert_root_at(node, index);
                    }
                }
            }
            if before_index != index {
                self.history.push(Command::Reorder {
                    from: before_index,
                    to: index,
                });
            }
        }

        for (index, item) in before.iter().enumerate() {
            if !after_by_id.contains_key(&item.id) {
                self.history.push(Command::Remove {
                    index,
                    item: item.clone(),
                });
                let _ = self.ids.remove(item.id);
                if let Some(node) = self.arena_nodes.remove(&item.id) {
                    self.arena.remove(node);
                }
            }
        }
        self.history.break_run();
    }

    pub(crate) fn mirror_undo(&mut self) -> bool {
        self.history.undo(&mut self.scene)
    }

    pub(crate) fn mirror_redo(&mut self) -> bool {
        self.history.redo(&mut self.scene)
    }

    pub(crate) fn index_of(&self, id: u32) -> Option<usize> {
        self.ids.get(id)
    }

    pub(crate) fn arena_rows(&self) -> Vec<u32> {
        self.arena
            .dfs()
            .into_iter()
            .filter(|node| self.arena.is_valid(*node))
            .map(|node| self.arena.payload(node))
            .collect()
    }

    pub(crate) fn query_point(&self, p: [f32; 2]) -> Vec<u32> {
        let mut out = self.bvh.query_point(p[0], p[1]);
        let mut seen: HashSet<u32> = out.iter().copied().collect();
        for node in self.arena.query_point(p) {
            if !self.arena.is_valid(node) {
                continue;
            }
            let id = self.arena.payload(node);
            if seen.insert(id) {
                out.push(id);
            }
        }
        out
    }

    pub(crate) fn query_rect(&self, rect: BvhAabb) -> Vec<u32> {
        self.bvh.query_rect(rect)
    }

    pub(crate) fn is_bvh_empty(&self) -> bool {
        self.bvh.is_empty() || self.bvh.len() == 0
    }

    pub(crate) fn input_move(&mut self, x: f32, y: f32) {
        self.input.push(InputEvent::MouseMove { x, y });
    }

    pub(crate) fn input_down(&mut self, x: f32, y: f32) {
        self.input.push(InputEvent::MouseDown { x, y });
    }

    pub(crate) fn input_up(&mut self) {
        self.input.push(InputEvent::MouseUp);
    }

    pub(crate) fn input_key(&mut self, key: char) {
        self.input.push(InputEvent::Key(key));
    }

    pub(crate) fn begin_frame(&mut self) {
        let _ = self.input.take_frame();
        let _ = self.dirty.drain();
        let results = self.workers.drain();
        for result in results {
            match result {
                JobResult::Tessellated {
                    item, triangles, ..
                } => {
                    self.triangles.insert(item, triangles);
                }
                JobResult::SvgReady { body, .. } => self.export_preview = Some(body),
                JobResult::FontsReady { names, .. } => self.font_probe = Some(names),
            }
        }
    }

    pub(crate) fn mark_dirty(&mut self, id: u32) -> u64 {
        let version = self.versions.entry(id).or_insert(0);
        *version = version.saturating_add(1);
        self.dirty.mark(id);
        self.workers.cancel_item(id, *version);
        *version
    }

    pub(crate) fn mark_dirty_with_bounds(&mut self, id: u32, bounds: BvhAabb) -> u64 {
        let version = self.mark_dirty(id);
        self.bvh.update_lazy(id, bounds);
        if let Some(node) = self.arena_nodes.get(&id).copied() {
            self.arena
                .update_bounds(node, [bounds.x0, bounds.y0, bounds.x1, bounds.y1]);
        }
        version
    }

    pub(crate) fn version(&self, id: u32) -> u64 {
        self.versions.get(&id).copied().unwrap_or(1)
    }

    pub(crate) fn cached_geometry(
        &self,
        id: u32,
        version: u64,
        build: impl FnOnce(&mut Vec<Pt>),
    ) -> Arc<Vec<Pt>> {
        if let Some(points) = self.geometry.borrow_mut().get(id, version) {
            return points;
        }
        let points = self.scratch.borrow_mut().with_buf(|buffer| {
            build(buffer);
            buffer.clone()
        });
        self.geometry.borrow_mut().put(id, version, points);
        self.geometry
            .borrow_mut()
            .get(id, version)
            .expect("geometry cache entry inserted")
    }

    pub(crate) fn text_metrics(
        &self,
        wrap_width: f32,
        scale: f32,
        height: f32,
        line_count: usize,
    ) -> Arc<LayoutMetrics> {
        let key = TextLayoutKey {
            doc_version: self.doc_version,
            wrap_width: wrap_width.max(0.).round() as u32,
            scale: (scale.max(0.) * 1000.).round() as u32,
        };
        self.text_layout
            .borrow_mut()
            .get_or_insert(key, || LayoutMetrics { height, line_count })
    }

    pub(crate) fn schedule_tessellation(&self, id: u32, points: Arc<Vec<Pt>>) {
        let version = self.version(id);
        let _ = self.workers.try_submit(Job::Tessellate {
            item: id,
            version,
            points,
        });
    }

    pub(crate) fn request_font_probe(&self) {
        self.workers.submit(Job::EnumerateFonts {
            version: self.doc_version,
        });
    }

    pub(crate) fn request_export_preview(&self) {
        self.workers.submit(Job::ExportSvg {
            version: self.doc_version,
            scene: self.scene.snapshot(),
        });
    }

    pub(crate) fn probed_fonts(&self) -> Option<Arc<Vec<String>>> {
        self.font_probe.clone()
    }

    pub(crate) fn tessellation(&self, id: u32) -> Option<Arc<Vec<Pt>>> {
        self.triangles.get(&id).cloned()
    }

    pub(crate) fn set_tool(&mut self, tool: Tool) {
        self.tools.set_base(tool);
    }

    pub(crate) fn current_tool(&self) -> Tool {
        self.tools.current()
    }

    pub(crate) fn push_temporary_hand(&mut self) {
        self.tools.push_temp(Tool::Hand);
    }

    pub(crate) fn pop_temporary_tool(&mut self) {
        let _ = self.tools.pop_temp();
    }

    pub(crate) fn history_lengths(&self) -> (usize, usize) {
        (self.history.undo_len(), self.history.redo_len())
    }
}

impl Default for PerfRuntime {
    fn default() -> Self {
        Self::new()
    }
}
