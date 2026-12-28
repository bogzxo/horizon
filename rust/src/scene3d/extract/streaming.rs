//! Apply changes to instance ranges without rebuilding the list of instances.
use super::*;
use crate::scene3d::streaming::{CELL, Cell, Detail, Loader, Node, Placement, Streaming3D, View};
use glam::Vec2;
use std::io::{BufWriter, Write};
use std::time::{Duration, Instant};

struct Loaded {
    groups: Vec<u32>,
    slots: Vec<u32>,
    kind: Detail,
    trees: u64,
    bushes:u64,
    count: usize,
    triangles:u64,
    generation: u64,
}

struct Fade {
    outgoing: Vec<Loaded>,
    incoming: Vec<(Node,u64)>,
    age: u32,
}

impl Loaded {
    fn fade(&self, renderer: &mut Extractor3D, age:u32, incoming:bool) {
        for i in 0..self.count {
            let at = if self.groups.is_empty() { self.slots[i] as usize } else {
                self.groups[i/64] as usize + i%64
            };
            let mut instance = renderer.instances[at];
            let masked = if instance.user & 0xffff0000 == 0x53540000 {
                instance.user & 512 != 0
            } else { instance.flags & INSTANCE_FORCE_MASKED != 0 };
            if age >= 6 {
                instance.user &= 1;
                if !masked { instance.flags &= !INSTANCE_FORCE_MASKED; }
            } else {
                instance.flags |= INSTANCE_FORCE_MASKED;
                instance.user = 0x53540000 | (age << 1) | (u32::from(incoming)<<8) | (u32::from(masked)<<9) | (instance.user & 1);
            }
            renderer.write(at,instance);
        }
    }
}

pub(super) struct Resident {
    loader: Loader,
    world: u64,
    templates: Vec<usize>,
    cells: HashMap<Node,Loaded>,
    count: [u64;3],
    bushes:[u64;3],
    world_bushes:u64,
    instances: usize,
    triangles:u64,
    per_mesh: Vec<u64>,
    generation:u64,
    fading:Vec<Fade>,
    last: Option<Vec2>,
    request: Option<View>,
    camera: Option<Camera>,
    log: Option<BufWriter<std::fs::File>>,
}

impl Resident {
    pub fn loading(&self) -> bool { self.count.iter().sum::<u64>() != self.world || self.bushes.iter().sum::<u64>() != self.world_bushes }

    fn new(config: &Streaming3D) -> Self {
        let log = std::env::var_os("HORIZON_STREAM_LOG").and_then(|file| {
            let mut out = BufWriter::new(std::fs::File::create(file).ok()?);
            writeln!(out,"frame,x,y,z,world,singles,grouped,proxy,cells,instances,slots,missing64,cell_us,source_triangles,fading,world_bushes,loaded_bushes,distant_bushes").ok()?;
            Some(out)
        });
        Self {
            loader: Loader::start(config.source.clone()), world: config.source.count(),
            templates: vec![], cells: HashMap::new(), count: [0;3], bushes:[0;3], world_bushes:config.source.bushes(), instances: 0, triangles:0, per_mesh:vec![], generation:0, fading:vec![],
            last: None, request: None, camera: None, log,
        }
    }

    fn request(&mut self, eye: Vec2) {
        let delta = eye - self.last.replace(eye).unwrap_or(eye);
        let lead = if delta.length() < 64.0 { (delta * 24.0).clamp_length_max(128.0) } else { Vec2::ZERO };
        let view = View { eye, ahead: eye + lead };
        if self.request.is_none_or(|v| v.eye.distance(eye) >= 12.0 || v.ahead.distance(view.ahead) >= 48.0) {
            self.loader.update(view);
            self.request = Some(view);
        }
    }

    fn missing(&self, eye: Vec2) -> usize {
        let lower = ((eye-64.0) / CELL).floor().as_ivec2();
        let upper = ((eye+64.0) / CELL).floor().as_ivec2();
        let mut missing = 0;
        for x in lower.x..=upper.x { for z in lower.y..=upper.y {
            let key = Node { x,z,level:0 };
            if key.distance(eye) <= 64.0 && !self.cells.get(&key).is_some_and(|c| c.kind == Detail::Trees) {
                missing += 1;
            }
        }}
        missing
    }

    fn remove(&mut self, key: Node) -> Loaded {
        let old = self.cells.remove(&key).expect("a node is retired once");
        self.count[old.kind as usize] -= old.trees;
        self.bushes[old.kind as usize] -= old.bushes;
        self.instances -= old.count;
        self.triangles -= old.triangles;
        old
    }

    fn advance(&mut self, renderer: &mut Extractor3D) {
        let mut fades = std::mem::take(&mut self.fading);
        for mut fade in fades.drain(..) {
            fade.age += 1;
            for (key,generation) in &fade.incoming {
                if let Some(cell) = self.cells.get(key) && cell.generation == *generation {
                    cell.fade(renderer,fade.age,true);
                }
            }
            if fade.age >= 6 {
                for old in fade.outgoing { Self::release(renderer,old); }
            } else {
                for old in &fade.outgoing { old.fade(renderer,fade.age,false); }
                self.fading.push(fade);
            }
        }
    }

    fn release(renderer: &mut Extractor3D, old: Loaded) {
        renderer.give_back(old.groups);
        for i in old.slots {
            renderer.write(i as usize, GpuInstance::zeroed());
            renderer.free.push(i);
        }
    }

    fn install(&mut self, renderer: &mut Extractor3D, key: Node, kind: Detail, cell: Cell) {
        let count = cell.terrain.len() + cell.plants.len();
        self.generation += 1;
        let mut entry = Loaded { groups: vec![], slots: vec![], kind, trees: cell.trees, bushes:cell.bushes, count, triangles:0, generation:self.generation };
        for (i, place) in cell.terrain.into_iter().chain(cell.plants).enumerate() {
            let at = if count < 32 {
                let at = renderer.vacant();
                entry.slots.push(at as u32);
                at
            } else {
                if i % 64 == 0 { entry.groups.push(renderer.group()); }
                entry.groups[i / 64] as usize + i % 64
            };
            entry.triangles += self.per_mesh[place.template];
            let template = renderer.instances[self.templates[place.template]];
            renderer.write(at, instance(template,place));
        }
        self.count[kind as usize] += cell.trees;
        self.bushes[kind as usize] += cell.bushes;
        self.instances += count;
        self.triangles += entry.triangles;
        self.cells.insert(key,entry);
    }
}

fn instance(template: GpuInstance, place: Placement) -> GpuInstance {
    let m = place.transform;
    let rows = m.matrix3.transpose();
    let t = m.translation;
    let world = [rows.x_axis.extend(t.x),rows.y_axis.extend(t.y),rows.z_axis.extend(t.z)].map(Into::into);
    GpuInstance { world, prev_world: world, max_scale: largest_scale(&m)*template.max_scale, tint:place.tint, ..template }
}

impl Extractor3D {
    pub(super) fn stream_cells(&mut self, world: &World, own: Option<(EntityId,Camera)>, views: &[ViewRequest3D]) -> Option<(EntityId,Camera)> {
        let Some(config) = world.resources.get::<Streaming3D>() else {
            if let Some(mut resident) = self.cells.take() {
                let keys:Vec<_> = resident.cells.keys().copied().collect();
                for key in keys { Resident::release(self,resident.remove(key)); }
                for fade in resident.fading { for old in fade.outgoing { Resident::release(self,old); } }
            }
            return own;
        };
        let camera = views.first().and_then(|v| v.camera).or(own.map(|(_,camera)|camera))?;
        let p = camera.position;
        let eye = Vec2::new(p.x,p.z);
        let start = Instant::now();
        let mut r = self.cells.take().unwrap_or_else(|| Box::new(Resident::new(config)));
        r.request(eye);
        if r.templates.is_empty() {
            let mut slots = HashMap::new();
            for (i,slot) in self.slots.iter().enumerate() {
                if let Some(slot) = slot && self.instances[i].flags & INSTANCE_VISIBLE != 0 &&
                    let Some(entity) = world.entity(slot.component.owner) {
                    slots.insert(entity.name.as_str(), i);
                }
            }
            if let Some(templates) = config.names.iter().map(|name| slots.get(name.as_str()).copied()).collect::<Option<Vec<_>>>() {
                r.per_mesh = templates.iter().map(|&i| self.slots[i].as_ref().and_then(|s| s.mesh)
                    .and_then(|m| self.meshes.get(m).1).map_or(0,|m| m.mesh.header().source_triangles)).collect();
                r.templates = templates;
            }
        }
        if !r.templates.is_empty() {
            // The template owns the texture reference for every placement of the same mesh.
            for &at in &r.templates {
                if let Some(sight) = &mut self.sights[at] {
                    sight.low = p-Vec3::splat(10.0);
                    sight.high = p+Vec3::splat(10.0);
                }
            }
            r.advance(self);
            while start.elapsed() < Duration::from_micros(720) {
                let Ok(batch) = r.loader.ready.get_mut().unwrap().try_recv() else { break };
                for change in batch {
                    let mut fade = Fade { incoming:vec![], outgoing:vec![],age:1 };
                    let blend = !change.remove.is_empty() && change.add.len() <= 4 && change.remove.len() <= 4;
                    for key in change.remove {
                        let old = r.remove(key);
                        if blend {
                            old.fade(self,1,false);
                            fade.outgoing.push(old);
                        } else { Resident::release(self,old); }
                    }
                    for (key,kind,data) in change.add {
                        r.install(self,key,kind,data);
                        if blend {
                            r.cells[&key].fade(self,1,true);
                            fade.incoming.push((key,r.generation));
                        }
                    }
                    if blend { r.fading.push(fade); }
                }
            }
        }
        let missing = r.missing(eye);
        if missing == 0 { r.camera = Some(camera); }
        let us = start.elapsed().as_micros();
        if let Some(log) = &mut r.log {
            let _ = writeln!(log,"{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",self.walks,p.x,p.y,p.z,r.world,
                r.count[0],r.count[1],r.count[2],r.cells.len(),r.instances,self.instances.len(),missing,us,r.triangles,r.fading.len(),r.world_bushes,r.bushes[0]+r.bushes[1],r.bushes[2]);
        }
        let result = own.map(|(id,now)| (id,r.camera.unwrap_or(now)));
        self.cells = Some(r);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene3d::streaming::CellSource;

    struct Example;

    impl CellSource for Example {
        fn roots(&self) -> Vec<Node> { vec![] }
        fn count(&self) -> u64 { 193 }
        fn load(&self, _: Node, kind: Detail) -> Cell {
            let place = Placement { template:0, transform:Affine3::IDENTITY, tint:u32::MAX };
            let count = if kind == Detail::Trees { 193 } else { 2 };
            Cell { plants:vec![place;count], terrain:vec![], trees:self.count(), bushes:0 }
        }
    }

    #[test]
    fn crossing_an_edge_a_hundred_times_reuses_slots_after_fade() {
        let config = Streaming3D { names:vec!["mesh".into()], source:Arc::new(Example) };
        let mut r = Resident::new(&config);
        let mut renderer = Extractor3D::default();
        let template = renderer.another();
        renderer.instances[template].flags = INSTANCE_VISIBLE;
        r.templates.push(template);
        r.per_mesh.push(100);
        let key = Node { x:0,z:0,level:0 };
        r.install(&mut renderer,key,Detail::Trees,Example.load(key,Detail::Trees));
        let mut baseline = None;
        for i in 0..=100 {
            let kind = if i % 2 == 0 { Detail::Canopy } else { Detail::Trees };
            let old = r.remove(key);
            r.install(&mut renderer,key,kind,Example.load(key,kind));
            r.fading.push(Fade { outgoing:vec![old], incoming:vec![(key,r.generation)],age:0 });
            for _ in 0..6 { r.advance(&mut renderer); }
            assert!(r.fading.is_empty());
            assert_eq!(r.count.iter().sum::<u64>(),193);
            assert_eq!(r.instances,renderer.instances.iter().filter(|i| i.flags & INSTANCE_VISIBLE != 0).count()-1);
            assert_eq!(r.triangles,r.instances as u64 * 100);
            if i%2 == 0 {
                let usage = (renderer.instances.len(),renderer.instances.capacity(),renderer.free.len(),renderer.free_groups.len());
                assert_eq!(usage,*baseline.get_or_insert(usage));
            }
        }
    }
}
