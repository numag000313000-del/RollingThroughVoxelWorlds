//! CPU port of Unity `FractalField.cs`. Must stay numerically identical to `FractalSDF`
//! in shaders/fractal_voxel.hlsl (used for spawn search now, collision in Phase 3).

use crate::math::Vec3;

pub const MENGER_CELL_SIZE: f32 = 128.0;
pub const MENGER_HALF_CELL: f32 = 64.0;
pub const WORLD_REPEAT_PERIOD: f32 = 256.0;

// Unity uses 6.28318530718f, which rounds to the same f32 as TAU
const TWO_PI: f32 = std::f32::consts::TAU;
const GYROID_K1: f32 = TWO_PI * 2.0 / WORLD_REPEAT_PERIOD;
const GYROID_K2: f32 = TWO_PI * 5.0 / WORLD_REPEAT_PERIOD;
const GYROID_K3: f32 = TWO_PI * 11.0 / WORLD_REPEAT_PERIOD;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TerrainType {
    MengerCathedral = 0,
    SandstoneCanyon = 1,
    GyroidCavern = 2,
    /// Test-only geometry: an infinite incline rising toward +Z; iterations = slope angle (deg)
    #[cfg(test)]
    TestRamp = 3,
}

fn repeat_centered(v: f32, period: f32) -> f32 {
    let half = period * 0.5;
    let t = v + half;
    t - period * (t / period).floor() - half
}

fn sd_box(x: f32, y: f32, z: f32, bx: f32, by: f32, bz: f32) -> f32 {
    let qx = x.abs() - bx;
    let qy = y.abs() - by;
    let qz = z.abs() - bz;
    let (ox, oy, oz) = (qx.max(0.0), qy.max(0.0), qz.max(0.0));
    let outside = (ox * ox + oy * oy + oz * oz).sqrt();
    let inside = qx.max(qy.max(qz)).min(0.0);
    outside + inside
}

fn gyroid(x: f32, y: f32, z: f32) -> f32 {
    x.sin() * y.cos() + y.sin() * z.cos() + z.sin() * x.cos()
}

fn smooth_step_range(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn smooth_min(a: f32, b: f32, k: f32) -> f32 {
    let h = (0.5 + 0.5 * (b - a) / k).clamp(0.0, 1.0);
    b + (a - b) * h - k * h * (1.0 - h)
}

fn evaluate_menger(p: Vec3, iterations: i32) -> f32 {
    let floor_dist = p.y + MENGER_CELL_SIZE;
    let px = repeat_centered(p.x + 32.0, MENGER_CELL_SIZE);
    let pz = repeat_centered(p.z + 32.0, MENGER_CELL_SIZE);
    let py = p.y + MENGER_HALF_CELL;

    let inv = 1.0 / MENGER_HALF_CELL;
    let (qx, qy, qz) = (px * inv, py * inv, pz * inv);
    let mut d = sd_box(qx, qy, qz, 1.0, 1.0, 1.0);

    let mut s = 1.0f32;
    for _ in 0..iterations {
        let fold = |v: f32| {
            let a = (v * s).abs();
            1.0 - (a - 2.0 * (a * 0.5).floor() - 1.0).abs()
        };
        let (ax, ay, az) = (fold(qx), fold(qy), fold(qz));
        s *= 3.0;
        let rx = (1.0 - 3.0 * ax).abs();
        let ry = (1.0 - 3.0 * ay).abs();
        let rz = (1.0 - 3.0 * az).abs();
        let da = rx.max(ry);
        let db = ry.max(rz);
        let dc = rz.max(rx);
        let c = (da.min(db.min(dc)) - 1.0) / s;
        if c > d {
            d = c;
        }
    }
    (d * MENGER_HALF_CELL).min(floor_dist)
}

fn evaluate_canyon(p: Vec3) -> f32 {
    let floor_dist = p.y + 128.0;
    let k1 = TWO_PI * 1.0 / WORLD_REPEAT_PERIOD;
    let k2 = TWO_PI * 3.0 / WORLD_REPEAT_PERIOD;
    let k3 = TWO_PI * 7.0 / WORLD_REPEAT_PERIOD;
    let kb = TWO_PI / 128.0;
    let (x, z) = (p.x, p.z);

    let h1 = (x * k1).sin() * (z * k1).cos() * 24.0;
    let h2 = (1.0 - ((x * k2 + z * k1 + 1.1).sin() + (z * k2 - x * k1 + 0.7).cos()).abs() * 0.5) * 20.0;
    let h3 = (x * k3 - z * k2).sin() * (z * k3 + x * k2).cos() * 4.5;
    let base_h = h1 + h2 + h3 - 10.0;

    let t_step = base_h / 8.0;
    let f_step = t_step - t_step.floor();
    let terraced = (t_step.floor() + smooth_step_range(0.18, 0.82, f_step)) * 8.0;
    let final_h = base_h + (terraced - base_h) * 0.55;
    let terrain_dist = (p.y - final_h) * 0.26;

    let bx = repeat_centered(x, 128.0);
    let bz = repeat_centered(z + 32.0, 128.0);
    let bridge_z = bz - 14.0 * (bx * kb).sin();
    let bridge_y = p.y - (14.0 * (bx * kb).cos() + 12.0);
    let qx = bridge_z.abs() - 6.5;
    let qy = bridge_y.abs() - 2.6;
    let (ox, oy) = (qx.max(0.0), qy.max(0.0));
    let bridge_dist = ((ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0)) * 0.55;

    smooth_min(terrain_dist, bridge_dist, 5.5).min(floor_dist)
}

fn evaluate_gyroid(p: Vec3) -> f32 {
    let floor_dist = p.y + 128.0;
    let g1 = gyroid(p.x * GYROID_K1, p.y * GYROID_K1, p.z * GYROID_K1);
    let g2 = gyroid(p.x * GYROID_K2 + 1.7, p.y * GYROID_K2 + 3.1, p.z * GYROID_K2 + 2.3) * 0.32;
    let g3 = gyroid(p.x * GYROID_K3 + 4.2, p.y * GYROID_K3 - 1.9, p.z * GYROID_K3 + 0.8) * 0.10;
    let cave = (g1 + g2 + g3 + 0.28) / 0.24;
    let top_clip = p.y - 36.0;
    cave.max(top_clip).min(floor_dist)
}

pub fn evaluate(p: Vec3, iterations: i32, terrain: TerrainType) -> f32 {
    match terrain {
        TerrainType::SandstoneCanyon => evaluate_canyon(p),
        TerrainType::GyroidCavern => evaluate_gyroid(p),
        TerrainType::MengerCathedral => evaluate_menger(p, iterations),
        #[cfg(test)]
        TerrainType::TestRamp => {
            let (sa, ca) = (iterations as f32).to_radians().sin_cos();
            p.y * ca - p.z * sa // plane y = z tan(a)
        }
    }
}

/// Camera collision (metric_sdf / sphere_cast_surface): central-difference step for the
/// gradient, and its lower clamp (the canyon's is >= 0.26 everywhere, the gyroid's goes to 0
/// only far from its surface; the same clamp as the baked distance volume)
const METRIC_GRAD_H: f32 = 0.05;
const METRIC_MIN_GRAD: f32 = 0.15;
/// Sphere cast: step = relax x (distance - radius), clamped (m); bisections of the last step
const SPHERE_CAST_RELAX: f32 = 0.8;
const SPHERE_CAST_MIN_STEP: f32 = 0.04;
const SPHERE_CAST_MAX_STEP: f32 = 0.5;
const SPHERE_CAST_MAX_STEPS: u32 = 192;
const SPHERE_CAST_BISECTIONS: u32 = 8;

/// The active terrain field: SDF + voxelization parameters (same as the GPU side).
#[derive(Clone, Copy, Debug)]
pub struct Field {
    pub terrain: TerrainType,
    pub iterations: i32,
    pub voxel_size: f32,
}

/// One sphere-vs-voxel-AABB contact.
#[derive(Clone, Copy, Debug)]
#[allow(dead_code)] // point / cell kept for debugging and future solvers
pub struct Contact {
    /// Closest point on the voxel box to the sphere centre
    pub point: Vec3,
    /// Push-out direction (from the box toward the sphere centre)
    pub normal: Vec3,
    /// Penetration depth (> 0)
    pub depth: f32,
    pub cell: [i32; 3],
}

impl Field {
    pub fn sdf(&self, p: Vec3) -> f32 {
        evaluate(p, self.iterations, self.terrain)
    }

    /// Development builds (U key): an open spot on a cave floor below `around` (below y = -20,
    /// at least 6 m of clear air above it), for inspecting the underground lighting and haze.
    /// `roofed`: a cave under rock instead (any floor below y = 0 whose air is closed off by
    /// rock above it, scanning down from y = 40), not the floor of a pit open to the sky.
    #[cfg(dev_tools)]
    pub fn find_cave_spot(&self, around: Vec3, roofed: bool) -> Option<Vec3> {
        let (y_start, floor_below) = if roofed { (40.0f32, 0.0f32) } else { (-4.0, -20.0) };
        // (out to 112 m: from the World 3 spawn the nearest roofed cave is ~60-100 m away)
        for (radius, count) in [(0.0f32, 1), (8.0, 8), (16.0, 12), (28.0, 16), (44.0, 20), (64.0, 24), (88.0, 28), (112.0, 32)] {
            for a in 0..count {
                let ang = TWO_PI * a as f32 / count as f32;
                let (x, z) = (around.x + ang.cos() * radius, around.z + ang.sin() * radius);
                let mut air = 0.0f32;
                let mut y = y_start;
                // roofed: only an air run below rock counts
                let mut covered = !roofed;
                while y > -126.0 {
                    if self.sdf(Vec3::new(x, y, z)) > 0.0 {
                        air += 0.5;
                    } else {
                        if air >= 6.0 && y < floor_below && covered {
                            let spot = Vec3::new(x, y + 0.5 + 1.35, z);
                            if self.has_clearance(spot, roofed) {
                                return Some(spot);
                            }
                        }
                        air = 0.0;
                        covered = true;
                    }
                    y -= 0.5;
                }
            }
        }
        None
    }

    /// Development builds' Y: a spot on World 1's lowest floor (y = -128, under the water of
    /// src/water.rs) near `around`, the ball 1.35 m over the floor (it drops in): an open place
    /// of the hall, at least 2.5 m from the pillars, under at least 6 m of air.
    #[cfg(dev_tools)]
    pub fn find_flooded_spot(&self, around: Vec3) -> Option<Vec3> {
        let floor = crate::water::FLOOR_Y;
        for (radius, count) in [(0.0f32, 1), (8.0, 8), (16.0, 12), (28.0, 16), (44.0, 20), (64.0, 24), (88.0, 28)] {
            for a in 0..count {
                let ang = TWO_PI * a as f32 / count as f32;
                let (x, z) = (around.x + ang.cos() * radius, around.z + ang.sin() * radius);
                // (the floor plane is part of the distance: 3 m up, >= 2.5 m means pillars >= 2.5 m away)
                if [3.0f32, 6.0].iter().all(|&h| self.sdf(Vec3::new(x, floor + h, z)) >= 2.5) {
                    return Some(Vec3::new(x, floor + 1.35, z));
                }
            }
        }
        None
    }

    /// Room for the ball around a debug warp spot. The Menger distance is metric (>= 1.1 m at
    /// the spot and 2.5 m above it); the Gyroid field is not (a 14 m cave peaks at ~0.6), so
    /// for the roofed caves the air is probed at points 1.2 m around and 2.5 m above instead.
    #[cfg(dev_tools)]
    fn has_clearance(&self, spot: Vec3, probe_points: bool) -> bool {
        if !probe_points {
            return self.sdf(spot) >= 1.1 && self.sdf(spot + Vec3::new(0.0, 2.5, 0.0)) >= 1.1;
        }
        [(0.0, 0.0, 0.0), (1.2, 0.0, 0.0), (-1.2, 0.0, 0.0), (0.0, 0.0, 1.2), (0.0, 0.0, -1.2), (0.0, 1.2, 0.0), (0.0, 2.5, 0.0)]
            .iter()
            .all(|&(dx, dy, dz)| self.sdf(spot + Vec3::new(dx, dy, dz)) > 0.0)
    }

    /// Macro surface normal: central-difference SDF gradient over ps (smooths out the
    /// voxel steps; used to drive the ball along the overall slope).
    pub fn macro_normal(&self, p: Vec3, eps: f32) -> Vec3 {
        let dx = Vec3::new(eps, 0.0, 0.0);
        let dy = Vec3::new(0.0, eps, 0.0);
        let dz = Vec3::new(0.0, 0.0, eps);
        Vec3::new(
            self.sdf(p + dx) - self.sdf(p - dx),
            self.sdf(p + dy) - self.sdf(p - dy),
            self.sdf(p + dz) - self.sdf(p - dz),
        )
        .normalize()
    }

    /// Gradient of the field (central differences over `h`), unnormalised
    fn gradient(&self, p: Vec3, h: f32) -> Vec3 {
        let (dx, dy, dz) = (Vec3::new(h, 0.0, 0.0), Vec3::new(0.0, h, 0.0), Vec3::new(0.0, 0.0, h));
        Vec3::new(
            self.sdf(p + dx) - self.sdf(p - dx),
            self.sdf(p + dy) - self.sdf(p - dy),
            self.sdf(p + dz) - self.sdf(p - dz),
        ) * (0.5 / h)
    }

    /// Metric distance to the continuous surface (camera collision). The canyon and gyroid
    /// fields are scaled (0.26 x the height difference, the gyroid sum / 0.24), so their raw
    /// value is not a distance; f / max(|grad f|, METRIC_MIN_GRAD) is, to first order, near
    /// the surface (underestimates where the gradient is flatter than the clamp). The Menger
    /// field is metric already (Lipschitz 1) and its creases would shrink a sampled gradient
    /// and inflate the estimate: used as it is.
    pub fn metric_sdf(&self, p: Vec3) -> f32 {
        let d = self.sdf(p);
        if self.terrain == TerrainType::MengerCathedral {
            return d;
        }
        d / self.gradient(p, METRIC_GRAD_H).length().max(METRIC_MIN_GRAD)
    }

    /// Unit surface normal of the continuous field at `p` (central differences, h = 5 cm)
    pub fn surface_normal(&self, p: Vec3) -> Vec3 {
        let g = self.gradient(p, METRIC_GRAD_H);
        if g.length() > 1e-6 { g.normalize() } else { Vec3::UP }
    }

    /// Sphere cast against the continuous surface: from `from` along unit `dir` up to `max`,
    /// the travel `t` at which a sphere of `radius` first touches it (metric distance of the
    /// centre = radius), refined by bisection to ~2 mm; None if the whole path is clear,
    /// Some(0) if the sphere touches already at `from`. Sphere tracing toward the offset
    /// surface with a relaxed, capped step (the first-order distance can overestimate far
    /// from the surface) and a minimum step, so grazing paths still advance.
    pub fn sphere_cast_surface(&self, from: Vec3, dir: Vec3, max: f32, radius: f32) -> Option<f32> {
        let mut d = self.metric_sdf(from);
        if d < radius {
            return Some(0.0);
        }
        let mut t = 0.0f32;
        for _ in 0..SPHERE_CAST_MAX_STEPS {
            if t >= max {
                return None;
            }
            let step = ((d - radius) * SPHERE_CAST_RELAX).clamp(SPHERE_CAST_MIN_STEP, SPHERE_CAST_MAX_STEP);
            let next = (t + step).min(max);
            let d_next = self.metric_sdf(from + dir * next);
            if d_next < radius {
                // clear at t, touching at next
                let (mut lo, mut hi) = (t, next);
                for _ in 0..SPHERE_CAST_BISECTIONS {
                    let mid = 0.5 * (lo + hi);
                    if self.metric_sdf(from + dir * mid) >= radius {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                return Some(lo);
            }
            t = next;
            d = d_next;
        }
        // (step budget spent on a long grazing path: stop where it is known to be clear)
        Some(t)
    }

    pub fn cell_of(&self, p: Vec3) -> [i32; 3] {
        let v = self.voxel_size;
        [(p.x / v).floor() as i32, (p.y / v).floor() as i32, (p.z / v).floor() as i32]
    }

    /// GPU `IsVoxelSolid`: SDF at the cell centre <= 0.
    pub fn is_voxel_solid(&self, c: [i32; 3]) -> bool {
        let v = self.voxel_size;
        let center = Vec3::new(
            (c[0] as f32 + 0.5) * v,
            (c[1] as f32 + 0.5) * v,
            (c[2] as f32 + 0.5) * v,
        );
        self.sdf(center) <= 0.0
    }

    /// Port of `FractalField.RaycastVoxel` (sphere-trace far away, 3D-DDA near surfaces).
    /// Returns (hit distance, hit face normal). `dir` must be normalized.
    pub fn raycast_voxel(&self, origin: Vec3, dir: Vec3, max_dist: f32) -> Option<(f32, Vec3)> {
        let v = self.voxel_size;
        let enter_band = v * 2.2;
        let exit_band = v * 3.8;
        let safe = |d: f32| if d.abs() < 1e-6 { if d >= 0.0 { 1e-6 } else { -1e-6 } } else { d };
        let inv = Vec3::new(1.0 / safe(dir.x), 1.0 / safe(dir.y), 1.0 / safe(dir.z));
        let step = [
            if dir.x >= 0.0 { 1 } else { -1 },
            if dir.y >= 0.0 { 1 } else { -1 },
            if dir.z >= 0.0 { 1 } else { -1 },
        ];
        let off = [
            if step[0] > 0 { 1.0 } else { 0.0 },
            if step[1] > 0 { 1.0 } else { 0.0 },
            if step[2] > 0 { 1.0 } else { 0.0 },
        ];
        let t_delta = [(v * inv.x).abs(), (v * inv.y).abs(), (v * inv.z).abs()];

        let mut t = 0.0f32;
        for _ in 0..64 {
            if t >= max_dist {
                return None;
            }
            let pos = origin + dir * t;
            let dist = self.sdf(pos);
            if dist > enter_band {
                t += (dist - v * 0.9).max(v * 0.5);
                continue;
            }

            let mut c = self.cell_of(pos);
            if self.is_voxel_solid(c) {
                return Some((t, -dir));
            }

            let mut t_max = [
                ((c[0] as f32 + off[0]) * v - pos.x) * inv.x,
                ((c[1] as f32 + off[1]) * v - pos.y) * inv.y,
                ((c[2] as f32 + off[2]) * v - pos.z) * inv.z,
            ];
            let mut local_t = 0.0f32;
            for dda in 0..64 {
                let axis = if t_max[0] < t_max[1] {
                    if t_max[0] < t_max[2] { 0 } else { 2 }
                } else if t_max[1] < t_max[2] {
                    1
                } else {
                    2
                };
                local_t = t_max[axis];
                t_max[axis] += t_delta[axis];
                c[axis] += step[axis];
                let mut n = [0.0f32; 3];
                n[axis] = -(step[axis] as f32);

                if t + local_t >= max_dist {
                    return None;
                }
                let center = Vec3::new(
                    (c[0] as f32 + 0.5) * v,
                    (c[1] as f32 + 0.5) * v,
                    (c[2] as f32 + 0.5) * v,
                );
                let cell_dist = self.sdf(center);
                if cell_dist <= 0.0 {
                    return Some((t + local_t, Vec3::new(n[0], n[1], n[2])));
                }
                if cell_dist > exit_band {
                    t += local_t + v * 0.1;
                    break;
                }
                if dda == 63 {
                    t += local_t + v * 0.1;
                }
            }
            let _ = local_t;
        }
        None
    }

    /// All solid voxel boxes overlapping the sphere, with push-out normal and depth.
    /// Input for the Phase 3b rigid-body solver.
    pub fn sphere_contacts(&self, center: Vec3, radius: f32, out: &mut Vec<Contact>) {
        out.clear();
        let v = self.voxel_size;
        // Cheap reject: far from any surface
        if self.sdf(center) > radius + v * 1.75 {
            return;
        }
        let lo = self.cell_of(center - Vec3::new(radius, radius, radius));
        let hi = self.cell_of(center + Vec3::new(radius, radius, radius));
        for cz in lo[2]..=hi[2] {
            for cy in lo[1]..=hi[1] {
                for cx in lo[0]..=hi[0] {
                    let c = [cx, cy, cz];
                    let bmin = Vec3::new(cx as f32 * v, cy as f32 * v, cz as f32 * v);
                    let bmax = bmin + Vec3::new(v, v, v);
                    let cp = Vec3::new(
                        center.x.clamp(bmin.x, bmax.x),
                        center.y.clamp(bmin.y, bmax.y),
                        center.z.clamp(bmin.z, bmax.z),
                    );
                    let d = center - cp;
                    let dist2 = d.dot(d);
                    if dist2 >= radius * radius || !self.is_voxel_solid(c) {
                        continue;
                    }
                    let dist = dist2.sqrt();
                    let (normal, depth) = if dist > 1e-5 {
                        (d * (1.0 / dist), radius - dist)
                    } else {
                        // Centre inside the box: push out along the shallowest axis
                        let pens = [
                            (center.x - bmin.x, Vec3::new(-1.0, 0.0, 0.0)),
                            (bmax.x - center.x, Vec3::new(1.0, 0.0, 0.0)),
                            (center.y - bmin.y, Vec3::new(0.0, -1.0, 0.0)),
                            (bmax.y - center.y, Vec3::new(0.0, 1.0, 0.0)),
                            (center.z - bmin.z, Vec3::new(0.0, 0.0, -1.0)),
                            (bmax.z - center.z, Vec3::new(0.0, 0.0, 1.0)),
                        ];
                        let (p, n) = pens
                            .iter()
                            .copied()
                            .min_by(|a, b| a.0.total_cmp(&b.0))
                            .unwrap();
                        (n, p + radius)
                    };
                    out.push(Contact { point: cp, normal, depth, cell: c });
                }
            }
        }
    }

    /// Sphere sweep along `dir` (Unity `Physics.SphereCast` equivalent, used for ground checks).
    /// Returns (travel distance to first contact, averaged contact normal).
    pub fn sphere_cast(&self, center: Vec3, radius: f32, dir: Vec3, max_dist: f32) -> Option<(f32, Vec3)> {
        let step = self.voxel_size * 0.2;
        let mut contacts = Vec::new();
        let mut t = 0.0f32;
        let mut prev_t = 0.0f32;
        while t <= max_dist + 1e-5 {
            self.sphere_contacts(center + dir * t, radius, &mut contacts);
            if !contacts.is_empty() {
                // refine between prev_t and t
                let (mut lo, mut hi) = (prev_t, t);
                for _ in 0..6 {
                    let mid = 0.5 * (lo + hi);
                    self.sphere_contacts(center + dir * mid, radius, &mut contacts);
                    if contacts.is_empty() { lo = mid } else { hi = mid }
                }
                self.sphere_contacts(center + dir * hi, radius, &mut contacts);
                let mut n = Vec3::ZERO;
                for c in &contacts {
                    n = n + c.normal * c.depth.max(1e-4);
                }
                return Some((if t == 0.0 { 0.0 } else { lo }, n.normalize()));
            }
            prev_t = t;
            if t >= max_dist {
                break;
            }
            t = (t + step).min(max_dist);
        }
        None
    }
}

/// Port of `FractalField.FindSafeSpawnPosition`.
pub fn find_safe_spawn(hint: Vec3, search_min_y: f32, search_max_y: f32, iterations: i32, terrain: TerrainType) -> Vec3 {
    let sdf = |p: Vec3| evaluate(p, iterations, terrain);
    let top_start_y = search_max_y.max(if terrain == TerrainType::MengerCathedral { 12.0 } else { 48.0 });
    let min_surface_y = search_min_y.max(-0.5);
    const SPAWN_OFFSET: f32 = 1.35;
    const RING_RADII: [f32; 8] = [0.0, 4.0, 9.0, 15.0, 22.0, 32.0, 44.0, 58.0];
    const RING_COUNTS: [i32; 8] = [1, 8, 12, 16, 20, 24, 28, 32];

    for pass in 0..2 {
        let min_clearance = if pass == 0 { 1.1 } else { 0.7 };
        let side = if pass == 0 { 1.5 } else { 0.85 };
        let wide_floor = pass == 0;

        for (radius, count) in RING_RADII.iter().zip(RING_COUNTS.iter()) {
            for a in 0..*count {
                let angle = TWO_PI * a as f32 / *count as f32;
                let x = hint.x + angle.cos() * radius;
                let z = hint.z + angle.sin() * radius;
                if sdf(Vec3::new(x, top_start_y, z)) <= 0.5 {
                    continue;
                }
                let mut y = top_start_y - 0.5;
                while y >= min_surface_y {
                    if sdf(Vec3::new(x, y, z)) <= 0.0 {
                        let (mut lo, mut hi) = (y, y + 0.5);
                        for _ in 0..5 {
                            let mid = 0.5 * (lo + hi);
                            if sdf(Vec3::new(x, mid, z)) <= 0.0 {
                                lo = mid;
                            } else {
                                hi = mid;
                            }
                        }
                        let surface_y = hi;
                        let spawn = Vec3::new(x, surface_y + SPAWN_OFFSET, z);
                        if spawn.y <= 0.25 {
                            break;
                        }
                        let clear_center = sdf(spawn) >= min_clearance;
                        let clear_head = sdf(spawn + Vec3::new(0.0, 2.5, 0.0)) >= min_clearance;
                        let clear_sides = sdf(spawn + Vec3::new(side, 0.0, 0.0)) >= 0.6
                            && sdf(spawn - Vec3::new(side, 0.0, 0.0)) >= 0.6
                            && sdf(spawn + Vec3::new(0.0, 0.0, side)) >= 0.6
                            && sdf(spawn - Vec3::new(0.0, 0.0, side)) >= 0.6;
                        let solid_floor = !wide_floor || {
                            let fy = surface_y - 0.45;
                            sdf(Vec3::new(x + 0.5, fy, z)) <= 0.05
                                && sdf(Vec3::new(x - 0.5, fy, z)) <= 0.05
                                && sdf(Vec3::new(x, fy, z + 0.5)) <= 0.05
                                && sdf(Vec3::new(x, fy, z - 0.5)) <= 0.05
                        };
                        if clear_center && clear_head && clear_sides && solid_floor {
                            return spawn;
                        }
                        break;
                    }
                    y -= 0.5;
                }
            }
        }
    }
    Vec3::new(hint.x, top_start_y.max(10.0), hint.z)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields() -> [Field; 3] {
        [TerrainType::MengerCathedral, TerrainType::SandstoneCanyon, TerrainType::GyroidCavern]
            .map(|terrain| Field { terrain, iterations: 4, voxel_size: 0.25 })
    }

    /// CSBakeSdf stores max(min(first-order distance, 2 m), raw field) for the canyon / gyroid
    /// (first-order = f / max(|grad f|, 0.15) x 0.85). From points all over the baked range,
    /// a step of the stored distance in any direction must (almost) never land inside rock.
    /// (Uncapped first-order distances failed this: 2.9 % of gyroid steps, up to 17 m deep.)
    #[test]
    fn normalised_distance_is_conservative() {
        const SAFETY: f32 = 0.85; // SDF_VOL_SAFETY
        const MIN_GRAD: f32 = 0.15; // SDF_VOL_MIN_GRAD
        let dirs: Vec<Vec3> = (0..32)
            .map(|i| {
                let y = 1.0 - 2.0 * (i as f32 + 0.5) / 32.0;
                let r = (1.0 - y * y).sqrt();
                let phi = i as f32 * 2.399_963;
                Vec3::new(phi.cos() * r, y, phi.sin() * r)
            })
            .collect();
        const FIRST_ORDER_CAP: f32 = 2.0; // SDF_VOL_FIRST_ORDER_CAP
        for terrain in [TerrainType::SandstoneCanyon, TerrainType::GyroidCavern] {
            let f = |p: Vec3| evaluate(p, 4, terrain);
            let norm = |p: Vec3| {
                let e = 0.25;
                let g = Vec3::new(
                    f(p + Vec3::new(e, 0.0, 0.0)) - f(p - Vec3::new(e, 0.0, 0.0)),
                    f(p + Vec3::new(0.0, e, 0.0)) - f(p - Vec3::new(0.0, e, 0.0)),
                    f(p + Vec3::new(0.0, 0.0, e)) - f(p - Vec3::new(0.0, 0.0, e)),
                ) * (1.0 / (2.0 * e));
                f(p) / g.length().max(MIN_GRAD) * SAFETY
            };
            let (mut checks, mut inside, mut worst) = (0u32, 0u32, 0.0f32);
            let mut rng = 0x1234_5678u32;
            let mut rnd = || {
                rng ^= rng << 13;
                rng ^= rng >> 17;
                rng ^= rng << 5;
                (rng >> 8) as f32 / 16_777_216.0
            };
            for _ in 0..3000 {
                let p = Vec3::new(rnd() * 256.0, -136.0 + rnd() * 192.0, rnd() * 256.0);
                // the CSBakeSdf formula
                let d = norm(p).min(FIRST_ORDER_CAP).max(f(p)).min(24.0);
                if d <= 0.05 {
                    continue;
                }
                for dir in &dirs {
                    checks += 1;
                    let q = p + *dir * d;
                    if f(q) < 0.0 {
                        inside += 1;
                        worst = worst.max(-norm(q) / SAFETY); // metric depth of the overstep
                    }
                }
            }
            let rate = inside as f32 / checks as f32;
            eprintln!("{terrain:?}: {checks} steps, {inside} end inside ({:.3} %), deepest {worst:.3} m", rate * 100.0);
            // rays use the exact SDF for their first 1.5 m and treat the volume as hit below
            // 0.05 m (shadows) / 0.3 m (GI rays): a rare overshoot under ~one voxel is harmless
            assert!(rate < 0.001, "{terrain:?}: {:.3} % of the steps overshoot", rate * 100.0);
            assert!(worst < 0.25, "{terrain:?}: a step ends {worst} m inside the rock");
        }
    }

    /// The shader stops shadow / GI / fog rays that climb above the terrain (TERRAIN_CEILING_Y
    /// in fractal_voxel.hlsl). Every world must stay below its ceiling, with margin:
    /// scan the full repeat period on a 1 m grid for the highest solid point.
    #[test]
    fn terrain_stays_below_shader_ceilings() {
        // (terrain, ceiling in the shader)
        for (terrain, ceiling) in
            [(TerrainType::MengerCathedral, 0.5f32), (TerrainType::SandstoneCanyon, 42.0), (TerrainType::GyroidCavern, 36.5)]
        {
            let mut top = f32::MIN;
            for ix in 0..256 {
                for iz in 0..256 {
                    let (x, z) = (ix as f32 + 0.37, iz as f32 + 0.61);
                    // walk down from well above the ceiling to the first solid point
                    let mut y = ceiling + 40.0;
                    while y > top && evaluate(Vec3::new(x, y, z), 4, terrain) > 0.0 {
                        y -= 0.25;
                    }
                    if y > top && evaluate(Vec3::new(x, y, z), 4, terrain) <= 0.0 {
                        top = y;
                    }
                }
            }
            eprintln!("{terrain:?}: highest solid point y = {top:.2} (shader ceiling {ceiling})");
            assert!(top < ceiling, "{terrain:?} reaches y = {top}, above the shader ceiling {ceiling}");
        }
    }

    /// The debug cave warp (U) finds a spot from the spawn: a Menger hall below y -20 in
    /// World 1, a cave under rock in World 3 (not the floor of an open pit)
    #[cfg(dev_tools)]
    #[test]
    fn debug_cave_warp_finds_a_spot_from_the_spawn() {
        let menger = Field { terrain: TerrainType::MengerCathedral, iterations: 4, voxel_size: 0.25 };
        let spawn = find_safe_spawn(Vec3::new(0.0, 4.0, 0.0), -20.0, 20.0, 4, menger.terrain);
        let spot = menger.find_cave_spot(spawn, false).expect("World 1 hall");
        assert!(spot.y < -18.0, "{spot:?}");
        let gyroid = Field { terrain: TerrainType::GyroidCavern, iterations: 4, voxel_size: 0.25 };
        let spawn = find_safe_spawn(Vec3::new(0.0, 20.0, 0.0), -60.0, 44.0, 4, gyroid.terrain);
        let spot = gyroid.find_cave_spot(spawn, true).expect("World 3 roofed cave");
        eprintln!("World 3 spawn {spawn:?} -> cave {spot:?}");
        // in the air, below y 0, with rock somewhere above it
        assert!(gyroid.sdf(spot) > 0.0 && spot.y < 0.0, "{spot:?}");
        assert!((1..320).any(|k| gyroid.sdf(spot + Vec3::new(0.0, k as f32 * 0.5, 0.0)) <= 0.0), "{spot:?} is open to the sky");
    }

    #[test]
    fn raycast_down_hits_spawn_floor() {
        for f in fields() {
            let spawn = find_safe_spawn(Vec3::new(0.0, 10.0, 0.0), -50.0, 50.0, f.iterations, f.terrain);
            let (t, n) = f.raycast_voxel(spawn, Vec3::new(0.0, -1.0, 0.0), 10.0).expect("hit");
            // spawn is 1.35 above the SDF surface; voxel surface within one voxel of it
            assert!((t - 1.35).abs() < 0.3, "{:?}: t = {t}", f.terrain);
            assert!(n.y > 0.9, "{:?}: normal {n:?}", f.terrain);
        }
    }

    #[test]
    fn resting_sphere_contacts_push_up() {
        for f in fields() {
            let spawn = find_safe_spawn(Vec3::new(0.0, 10.0, 0.0), -50.0, 50.0, f.iterations, f.terrain);
            let (t, _) = f.raycast_voxel(spawn, Vec3::new(0.0, -1.0, 0.0), 10.0).unwrap();
            let floor_y = spawn.y - t;
            let center = Vec3::new(spawn.x, floor_y + 0.4, spawn.z); // 0.1 m sunk
            let mut cs = Vec::new();
            f.sphere_contacts(center, 0.5, &mut cs);
            assert!(!cs.is_empty(), "{:?}", f.terrain);
            let deepest = cs.iter().max_by(|a, b| a.depth.total_cmp(&b.depth)).unwrap();
            assert!(deepest.normal.y > 0.7 && (deepest.depth - 0.1).abs() < 0.05, "{:?}: {deepest:?}", f.terrain);

            // Sphere cast from 2 m above lands on the same floor
            let start = Vec3::new(spawn.x, floor_y + 2.5, spawn.z);
            let (d, n) = f.sphere_cast(start, 0.5, Vec3::new(0.0, -1.0, 0.0), 5.0).expect("cast hit");
            assert!((d - 2.0).abs() < 0.08 && n.y > 0.7, "{:?}: d = {d}, n = {n:?}", f.terrain);
        }
    }
}
