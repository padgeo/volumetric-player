/// Half the vertical field of view, as a tangent.
const TAN: f32 = 0.3;
/// Stop just short of straight up and down, where turning would flip the picture.
const STEEPEST: f32 = 1.5;
const ZOOM: std::ops::RangeInclusive<f32> = 0.5..=4.0;

/// A camera that circles a clip and always looks at its middle.
#[derive(Clone, Copy, Debug)]
pub struct Camera {
    centre: [f32; 3],
    /// Radius of a ball around the whole clip.
    radius: f32,
    aspect: f32,
    turn: f32,
    tilt: f32,
    zoom: f32,
}

impl Camera {
    /// Looks along -z at the middle of a box. Everything within `radius` of there is visible from every side.
    pub fn new(min: [f32; 3], max: [f32; 3], radius: f32, aspect: f32) -> Self {
        Self {
            centre: std::array::from_fn(|i| (min[i] + max[i]) / 2.0),
            radius: radius.max(1e-3),
            aspect,
            turn: 0.0,
            tilt: 0.0,
            zoom: 1.0,
        }
    }

    pub fn set_aspect(&mut self, aspect: f32) {
        self.aspect = aspect;
    }

    /// Moves around the clip, in radians. Positive values move the camera right and up.
    pub fn orbit(&mut self, right: f32, up: f32) {
        if right.is_finite() && up.is_finite() {
            self.turn = (self.turn + right) % std::f32::consts::TAU;
            self.tilt = (self.tilt + up).clamp(-STEEPEST, STEEPEST);
        }
    }

    /// Magnifies by a factor, within limits.
    pub fn zoom(&mut self, factor: f32) {
        if factor.is_finite() && factor > 0.0 {
            self.zoom = (self.zoom * factor).clamp(*ZOOM.start(), *ZOOM.end());
        }
    }

    pub fn reset(&mut self) {
        (self.turn, self.tilt, self.zoom) = (0.0, 0.0, 1.0);
    }

    /// Unit vectors that point right, up and back towards the camera.
    fn axes(&self) -> [[f32; 3]; 3] {
        let ((st, ct), (su, cu)) = (self.turn.sin_cos(), self.tilt.sin_cos());
        [[ct, 0.0, -st], [-st * su, cu, -ct * su], [st * cu, su, ct * cu]]
    }

    fn distance(&self) -> f32 {
        let narrowest = TAN * self.aspect.min(1.0);
        // Distance at which the ball just touches the edge of the view.
        self.radius * (1.0 + narrowest * narrowest).sqrt() / narrowest / self.zoom
    }

    pub fn eye(&self) -> [f32; 3] {
        let back = self.axes()[2];
        std::array::from_fn(|i| self.centre[i] + back[i] * self.distance())
    }

    /// Column-major, with depth from 0 to 1 as wgpu expects.
    pub fn matrix(&self) -> [[f32; 4]; 4] {
        let ([right, up, back], eye, distance) = (self.axes(), self.eye(), self.distance());
        let near = (distance - self.radius * 1.05).max(self.radius * 0.02);
        let far = distance + self.radius * 1.05;
        let (sx, sy, sz) = (1.0 / (TAN * self.aspect), 1.0 / TAN, far / (near - far));
        let dot = |a: [f32; 3]| a[0] * eye[0] + a[1] * eye[1] + a[2] * eye[2];
        let column = |x: f32, y: f32, z: f32, w: f32| [x * sx, y * sy, z * sz + w * sz * near, -z];
        [
            column(right[0], up[0], back[0], 0.0),
            column(right[1], up[1], back[1], 0.0),
            column(right[2], up[2], back[2], 0.0),
            column(-dot(right), -dot(up), -dot(back), 1.0),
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

    const MIN: [f32; 3] = [-0.9, -1.2, -0.6];
    const MAX: [f32; 3] = [0.9, 1.3, 0.7];
    const RADIUS: f32 = 1.68; // to the corners

    #[test]
    fn the_whole_clip_stays_visible_from_every_side() {
        for aspect in [0.4, 1.0, 2.5] {
            let mut c = Camera::new(MIN, MAX, RADIUS, aspect);
            for _ in 0..200 {
                c.orbit(0.37, 0.05);
                let m = c.matrix();
                for corner in 0..8 {
                    let p: [f32; 3] = std::array::from_fn(|i| if corner >> i & 1 == 0 { MIN[i] } else { MAX[i] });
                    assert!(c.project(p).iter().all(|v| (0.0..=1.0).contains(v)), "{c:?} {p:?}");
                    let row = |r: usize| m[0][r] * p[0] + m[1][r] * p[1] + m[2][r] * p[2] + m[3][r];
                    assert!((0.0..=1.0).contains(&(row(2) / row(3))), "{c:?} {p:?}");
                }
            }
        }
    }

    #[test]
    fn directions_are_what_a_person_expects() {
        let mut c = Camera::new(MIN, MAX, RADIUS, 1.0);
        let x = |c: &Camera, p| c.project(p)[0];
        let y = |c: &Camera, p| c.project(p)[1];
        assert!(x(&c, [0.5, 0.0, 0.0]) > 0.5 && y(&c, [0.0, 1.0, 0.0]) < 0.5);
        c.orbit(0.5, 0.0); // moving right brings the camera towards +x, so near points slide left
        assert!(c.eye()[0] > 0.0 && x(&c, [0.0, 0.0, 0.6]) < x(&c, [0.0, 0.0, -0.6]));
        c.orbit(0.0, 9.0);
        assert!(c.eye()[1] > 0.0 && c.matrix().as_flattened().iter().all(|v| v.is_finite()));
        c.reset();
        let wide = x(&c, [0.5, 0.0, 0.0]);
        c.zoom(2.0);
        assert!(x(&c, [0.5, 0.0, 0.0]) > wide);
        c.zoom(f32::NAN);
        c.orbit(f32::INFINITY, 0.0);
        assert!(c.eye().iter().all(|v| v.is_finite()));
    }
}
