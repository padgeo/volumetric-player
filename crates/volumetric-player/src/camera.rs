/// Half the vertical field of view, as a tangent.
const TAN: f32 = 0.3;

/// A camera that looks along -z and fits a box into the picture.
#[derive(Clone, Copy, Debug)]
pub struct Camera {
    eye: [f32; 3],
    aspect: f32,
    near: f32,
    far: f32,
}

impl Camera {
    pub fn fit(min: [f32; 3], max: [f32; 3], aspect: f32) -> Self {
        let centre = |i: usize| (min[i] + max[i]) / 2.0;
        let half = |i: usize| ((max[i] - min[i]) / 2.0).max(1e-3);
        let distance = 1.08 * half(1).max(half(0) / aspect) / TAN;
        let depth = distance + 2.0 * half(2);
        Self {
            eye: [centre(0), centre(1), max[2] + distance],
            aspect,
            near: distance * 0.1,
            far: depth * 1.1,
        }
    }

    /// Column-major, with depth from 0 to 1 as wgpu expects.
    pub fn matrix(&self) -> [[f32; 4]; 4] {
        let (x, y) = (1.0 / (TAN * self.aspect), 1.0 / TAN);
        let z = self.far / (self.near - self.far);
        let [ex, ey, ez] = self.eye;
        [
            [x, 0.0, 0.0, 0.0],
            [0.0, y, 0.0, 0.0],
            [0.0, 0.0, z, -1.0],
            [-ex * x, -ey * y, -ez * z + z * self.near, ez],
        ]
    }

    /// Where a point lands in the picture, from (0, 0) at the top left to (1, 1).
    pub fn project(&self, p: [f32; 3]) -> [f32; 2] {
        let m = self.matrix();
        let row = |r: usize| m[0][r] * p[0] + m[1][r] * p[1] + m[2][r] * p[2] + m[3][r];
        [0.5 + 0.5 * row(0) / row(3), 0.5 - 0.5 * row(1) / row(3)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_whole_box_is_visible_at_any_shape_of_window() {
        let (min, max) = ([-0.9, -1.2, -0.6], [0.9, 1.3, 0.7]);
        for aspect in [0.4, 1.0, 2.5] {
            let c = Camera::fit(min, max, aspect);
            let m = c.matrix();
            for corner in 0..8 {
                let p = [0, 1, 2].map(|i| if corner >> i & 1 == 0 { min[i] } else { max[i] });
                assert!(c.project(p).iter().all(|v| (0.0..=1.0).contains(v)), "{aspect} {p:?}");
                let depth = (m[2][2] * p[2] + m[3][2]) / (m[2][3] * p[2] + m[3][3]);
                assert!((0.0..=1.0).contains(&depth), "{aspect} {p:?} {depth}");
            }
        }
        let top = Camera::fit(min, max, 1.0).project([0.0, 1.0, 0.0]);
        assert!(top[1] < 0.5, "up must be up");
    }
}
