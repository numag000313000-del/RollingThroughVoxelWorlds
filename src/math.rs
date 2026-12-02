//! Minimal math. Left-handed (+X right, +Y up, +Z forward), D3D clip z in [0, 1].
//! `Mat4` is column-major: `cols[c][r]`, matching HLSL column_major + `mul(M, v)`.

use std::ops::{Add, Mul, Neg, Sub};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Vec3 {
    pub const ZERO: Vec3 = Vec3::new(0.0, 0.0, 0.0);
    pub const UP: Vec3 = Vec3::new(0.0, 1.0, 0.0);

    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }
    pub fn dot(self, o: Vec3) -> f32 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }
    pub fn cross(self, o: Vec3) -> Vec3 {
        Vec3::new(
            self.y * o.z - self.z * o.y,
            self.z * o.x - self.x * o.z,
            self.x * o.y - self.y * o.x,
        )
    }
    pub fn length(self) -> f32 {
        self.dot(self).sqrt()
    }
    pub fn normalize(self) -> Vec3 {
        let l = self.length();
        if l > 1e-8 {
            self * (1.0 / l)
        } else {
            Vec3::ZERO
        }
    }
}

impl Add for Vec3 {
    type Output = Vec3;
    fn add(self, o: Vec3) -> Vec3 {
        Vec3::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}
impl Sub for Vec3 {
    type Output = Vec3;
    fn sub(self, o: Vec3) -> Vec3 {
        Vec3::new(self.x - o.x, self.y - o.y, self.z - o.z)
    }
}
impl Mul<f32> for Vec3 {
    type Output = Vec3;
    fn mul(self, s: f32) -> Vec3 {
        Vec3::new(self.x * s, self.y * s, self.z * s)
    }
}
impl Neg for Vec3 {
    type Output = Vec3;
    fn neg(self) -> Vec3 {
        Vec3::new(-self.x, -self.y, -self.z)
    }
}

impl Vec3 {
    pub fn to4(self, w: f32) -> [f32; 4] {
        [self.x, self.y, self.z, w]
    }
}

/// Unit quaternion (x, y, z, w).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quat {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

impl Quat {
    pub const IDENTITY: Quat = Quat { x: 0.0, y: 0.0, z: 0.0, w: 1.0 };

    pub fn from_axis_angle(axis: Vec3, angle: f32) -> Quat {
        let a = axis.normalize();
        let (s, c) = (angle * 0.5).sin_cos();
        Quat { x: a.x * s, y: a.y * s, z: a.z * s, w: c }
    }

    pub fn normalize(self) -> Quat {
        let l = (self.x * self.x + self.y * self.y + self.z * self.z + self.w * self.w).sqrt();
        if l < 1e-8 {
            return Quat::IDENTITY;
        }
        Quat { x: self.x / l, y: self.y / l, z: self.z / l, w: self.w / l }
    }

    pub fn to4(self) -> [f32; 4] {
        [self.x, self.y, self.z, self.w]
    }

    /// Unity `Quaternion.Euler(x, y, z)` (applied Z, then X, then Y).
    pub fn euler_deg(x: f32, y: f32, z: f32) -> Quat {
        let e = |axis: Vec3, deg: f32| Quat::from_axis_angle(axis, deg.to_radians());
        (e(Vec3::UP, y) * e(Vec3::new(1.0, 0.0, 0.0), x) * e(Vec3::new(0.0, 0.0, 1.0), z)).normalize()
    }

    pub fn rotate(self, v: Vec3) -> Vec3 {
        let q = Vec3::new(self.x, self.y, self.z);
        let t = q.cross(v) * 2.0;
        v + t * self.w + q.cross(t)
    }

    /// Unity `Quaternion.Slerp` (shortest path, t clamped).
    pub fn slerp(a: Quat, b: Quat, t: f32) -> Quat {
        let t = t.clamp(0.0, 1.0);
        let mut b = b;
        let mut d = a.x * b.x + a.y * b.y + a.z * b.z + a.w * b.w;
        if d < 0.0 {
            b = Quat { x: -b.x, y: -b.y, z: -b.z, w: -b.w };
            d = -d;
        }
        let (wa, wb) = if d > 0.9995 {
            (1.0 - t, t)
        } else {
            let th = d.acos();
            let s = th.sin();
            (((1.0 - t) * th).sin() / s, (t * th).sin() / s)
        };
        Quat {
            x: a.x * wa + b.x * wb,
            y: a.y * wa + b.y * wb,
            z: a.z * wa + b.z * wb,
            w: a.w * wa + b.w * wb,
        }
        .normalize()
    }
}

impl Mul for Quat {
    type Output = Quat;
    /// Hamilton product: (self * o) applies `o` first, then `self`.
    fn mul(self, o: Quat) -> Quat {
        Quat {
            w: self.w * o.w - self.x * o.x - self.y * o.y - self.z * o.z,
            x: self.w * o.x + self.x * o.w + self.y * o.z - self.z * o.y,
            y: self.w * o.y - self.x * o.z + self.y * o.w + self.z * o.x,
            z: self.w * o.z + self.x * o.y - self.y * o.x + self.z * o.w,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct Mat4 {
    pub cols: [[f32; 4]; 4],
}

impl Default for Mat4 {
    fn default() -> Self {
        Mat4::IDENTITY
    }
}

impl Mat4 {
    pub const IDENTITY: Mat4 = Mat4 {
        cols: [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ],
    };

    /// Build from row-major rows (as written on paper).
    pub fn from_rows(r: [[f32; 4]; 4]) -> Mat4 {
        let mut cols = [[0.0; 4]; 4];
        for (ri, row) in r.iter().enumerate() {
            for (ci, v) in row.iter().enumerate() {
                cols[ci][ri] = *v;
            }
        }
        Mat4 { cols }
    }

    pub fn translation(t: Vec3) -> Mat4 {
        Mat4::from_rows([
            [1.0, 0.0, 0.0, t.x],
            [0.0, 1.0, 0.0, t.y],
            [0.0, 0.0, 1.0, t.z],
            [0.0, 0.0, 0.0, 1.0],
        ])
    }

    #[inline]
    pub fn at(&self, row: usize, col: usize) -> f32 {
        self.cols[col][row]
    }

    /// Left-handed look-to view matrix (camera looks down +Z in view space).
    pub fn look_to_lh(eye: Vec3, forward: Vec3, up: Vec3) -> Mat4 {
        let f = forward.normalize();
        let r = up.cross(f).normalize();
        let u = f.cross(r);
        Mat4::from_rows([
            [r.x, r.y, r.z, -r.dot(eye)],
            [u.x, u.y, u.z, -u.dot(eye)],
            [f.x, f.y, f.z, -f.dot(eye)],
            [0.0, 0.0, 0.0, 1.0],
        ])
    }

    /// Left-handed perspective, clip z in [0, 1] (near = 0, far = 1).
    pub fn perspective_lh(fov_y_rad: f32, aspect: f32, near: f32, far: f32) -> Mat4 {
        let ys = 1.0 / (fov_y_rad * 0.5).tan();
        let xs = ys / aspect;
        let q = far / (far - near);
        Mat4::from_rows([
            [xs, 0.0, 0.0, 0.0],
            [0.0, ys, 0.0, 0.0],
            [0.0, 0.0, q, -near * q],
            [0.0, 0.0, 1.0, 0.0],
        ])
    }

    pub fn inverse(&self) -> Mat4 {
        // Row-major flat copy, then standard cofactor expansion.
        let mut m = [0.0f32; 16];
        for r in 0..4 {
            for c in 0..4 {
                m[r * 4 + c] = self.at(r, c);
            }
        }
        let mut inv = [0.0f32; 16];
        inv[0] = m[5] * m[10] * m[15] - m[5] * m[11] * m[14] - m[9] * m[6] * m[15]
            + m[9] * m[7] * m[14] + m[13] * m[6] * m[11] - m[13] * m[7] * m[10];
        inv[4] = -m[4] * m[10] * m[15] + m[4] * m[11] * m[14] + m[8] * m[6] * m[15]
            - m[8] * m[7] * m[14] - m[12] * m[6] * m[11] + m[12] * m[7] * m[10];
        inv[8] = m[4] * m[9] * m[15] - m[4] * m[11] * m[13] - m[8] * m[5] * m[15]
            + m[8] * m[7] * m[13] + m[12] * m[5] * m[11] - m[12] * m[7] * m[9];
        inv[12] = -m[4] * m[9] * m[14] + m[4] * m[10] * m[13] + m[8] * m[5] * m[14]
            - m[8] * m[6] * m[13] - m[12] * m[5] * m[10] + m[12] * m[6] * m[9];
        inv[1] = -m[1] * m[10] * m[15] + m[1] * m[11] * m[14] + m[9] * m[2] * m[15]
            - m[9] * m[3] * m[14] - m[13] * m[2] * m[11] + m[13] * m[3] * m[10];
        inv[5] = m[0] * m[10] * m[15] - m[0] * m[11] * m[14] - m[8] * m[2] * m[15]
            + m[8] * m[3] * m[14] + m[12] * m[2] * m[11] - m[12] * m[3] * m[10];
        inv[9] = -m[0] * m[9] * m[15] + m[0] * m[11] * m[13] + m[8] * m[1] * m[15]
            - m[8] * m[3] * m[13] - m[12] * m[1] * m[11] + m[12] * m[3] * m[9];
        inv[13] = m[0] * m[9] * m[14] - m[0] * m[10] * m[13] - m[8] * m[1] * m[14]
            + m[8] * m[2] * m[13] + m[12] * m[1] * m[10] - m[12] * m[2] * m[9];
        inv[2] = m[1] * m[6] * m[15] - m[1] * m[7] * m[14] - m[5] * m[2] * m[15]
            + m[5] * m[3] * m[14] + m[13] * m[2] * m[7] - m[13] * m[3] * m[6];
        inv[6] = -m[0] * m[6] * m[15] + m[0] * m[7] * m[14] + m[4] * m[2] * m[15]
            - m[4] * m[3] * m[14] - m[12] * m[2] * m[7] + m[12] * m[3] * m[6];
        inv[10] = m[0] * m[5] * m[15] - m[0] * m[7] * m[13] - m[4] * m[1] * m[15]
            + m[4] * m[3] * m[13] + m[12] * m[1] * m[7] - m[12] * m[3] * m[5];
        inv[14] = -m[0] * m[5] * m[14] + m[0] * m[6] * m[13] + m[4] * m[1] * m[14]
            - m[4] * m[2] * m[13] - m[12] * m[1] * m[6] + m[12] * m[2] * m[5];
        inv[3] = -m[1] * m[6] * m[11] + m[1] * m[7] * m[10] + m[5] * m[2] * m[11]
            - m[5] * m[3] * m[10] - m[9] * m[2] * m[7] + m[9] * m[3] * m[6];
        inv[7] = m[0] * m[6] * m[11] - m[0] * m[7] * m[10] - m[4] * m[2] * m[11]
            + m[4] * m[3] * m[10] + m[8] * m[2] * m[7] - m[8] * m[3] * m[6];
        inv[11] = -m[0] * m[5] * m[11] + m[0] * m[7] * m[9] + m[4] * m[1] * m[11]
            - m[4] * m[3] * m[9] - m[8] * m[1] * m[7] + m[8] * m[3] * m[5];
        inv[15] = m[0] * m[5] * m[10] - m[0] * m[6] * m[9] - m[4] * m[1] * m[10]
            + m[4] * m[2] * m[9] + m[8] * m[1] * m[6] - m[8] * m[2] * m[5];

        let det = m[0] * inv[0] + m[1] * inv[4] + m[2] * inv[8] + m[3] * inv[12];
        if det.abs() < 1e-20 {
            return Mat4::IDENTITY;
        }
        let inv_det = 1.0 / det;
        let mut rows = [[0.0f32; 4]; 4];
        for r in 0..4 {
            for c in 0..4 {
                rows[r][c] = inv[r * 4 + c] * inv_det;
            }
        }
        Mat4::from_rows(rows)
    }
}

impl Mul for Mat4 {
    type Output = Mat4;
    fn mul(self, o: Mat4) -> Mat4 {
        let rows: [[f32; 4]; 4] = std::array::from_fn(|r| {
            std::array::from_fn(|c| (0..4).map(|k| self.at(r, k) * o.at(k, c)).sum())
        });
        Mat4::from_rows(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn xform(m: &Mat4, v: [f32; 4]) -> [f32; 4] {
        std::array::from_fn(|r| (0..4).map(|c| m.at(r, c) * v[c]).sum())
    }

    #[test]
    fn view_proj_conventions() {
        let view = Mat4::look_to_lh(Vec3::ZERO, Vec3::new(0.0, 0.0, 1.0), Vec3::UP);
        let proj = Mat4::perspective_lh(1.0, 16.0 / 9.0, 0.1, 100.0);
        let vp = proj * view;
        // point straight ahead -> center, depth in (0,1)
        let c = xform(&vp, [0.0, 0.0, 10.0, 1.0]);
        assert!((c[0] / c[3]).abs() < 1e-5 && (c[1] / c[3]).abs() < 1e-5);
        assert!(c[2] / c[3] > 0.0 && c[2] / c[3] < 1.0);
        // +X world -> right of screen, +Y world -> top of screen
        let r = xform(&vp, [1.0, 0.0, 10.0, 1.0]);
        assert!(r[0] / r[3] > 0.0);
        let u = xform(&vp, [0.0, 1.0, 10.0, 1.0]);
        assert!(u[1] / u[3] > 0.0);
        // near plane -> 0, far plane -> 1
        let n = xform(&vp, [0.0, 0.0, 0.1, 1.0]);
        assert!((n[2] / n[3]).abs() < 1e-5);
        let f = xform(&vp, [0.0, 0.0, 100.0, 1.0]);
        assert!((f[2] / f[3] - 1.0).abs() < 1e-4);
        // inverse round-trip
        let id = vp * vp.inverse();
        for r in 0..4 {
            for c in 0..4 {
                let e = if r == c { 1.0 } else { 0.0 };
                assert!((id.at(r, c) - e).abs() < 1e-4);
            }
        }
    }
}
