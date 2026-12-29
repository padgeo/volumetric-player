//! Reads the part of the OBJ format that mesh sequences use.

use std::collections::HashMap;

use anyhow::{Context, Result, bail, ensure};
use volumetric_core::Topology;

pub struct Mesh {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub topology: Topology,
}

fn numbers<const N: usize>(words: &[&str]) -> Result<[f32; N]> {
    ensure!(words.len() >= N, "expected {N} numbers");
    let mut out = [0.0; N];
    for (o, w) in out.iter_mut().zip(words) {
        *o = w.parse().with_context(|| format!("{w:?} is not a number"))?;
    }
    Ok(out)
}

/// OBJ counts from 1, or backwards from the end with negative numbers.
fn lookup<T: Copy>(list: &[T], word: &str) -> Result<T> {
    let n: i64 = word.parse().with_context(|| format!("{word:?} is not an index"))?;
    let at = if n < 0 { list.len() as i64 + n } else { n - 1 };
    usize::try_from(at)
        .ok()
        .and_then(|i| list.get(i))
        .copied()
        .with_context(|| format!("index {n} does not exist"))
}

pub fn parse(text: &str) -> Result<Mesh> {
    let (mut v, mut vt, mut vn) = (vec![], vec![], vec![]);
    let mut mesh = Mesh {
        positions: vec![],
        normals: vec![],
        topology: Topology {
            indices: vec![],
            uvs: vec![],
        },
    };
    // Each distinct corner becomes one vertex, numbered in the order it is first used.
    // Frames with the same faces therefore get the same topology.
    let mut corners: HashMap<&str, u32> = HashMap::new();
    let mut lines = text.lines().enumerate();
    lines.try_for_each(|(number, line)| {
        let words: Vec<&str> = line.split('#').next().unwrap_or_default().split_whitespace().collect();
        let Some((kind, rest)) = words.split_first() else {
            return Ok(());
        };
        let mut read = || -> Result<()> {
            match *kind {
                "v" => v.push(numbers::<3>(rest)?),
                "vn" => vn.push(numbers::<3>(rest)?),
                "vt" => {
                    let [u, from_bottom] = numbers::<2>(rest)?;
                    vt.push([u, 1.0 - from_bottom]);
                }
                "f" => {
                    ensure!(rest.len() >= 3, "a face needs at least 3 corners");
                    let mut face = vec![];
                    for corner in rest {
                        let parts: Vec<&str> = corner.split('/').collect();
                        let [p, t, n] = parts[..] else {
                            bail!("{corner:?} needs a position, UV and normal, as in 1/1/1")
                        };
                        ensure!(!t.is_empty() && !n.is_empty(), "{corner:?} is missing its UV or normal");
                        let (p, t, n) = (lookup(&v, p)?, lookup(&vt, t)?, lookup(&vn, n)?);
                        let next = mesh.positions.len() as u32;
                        // Negative indices mean something else later in the file, so never reuse them.
                        let known = if corner.contains('-') {
                            None
                        } else {
                            corners.get(corner).copied()
                        };
                        face.push(known.unwrap_or_else(|| {
                            mesh.positions.push(p);
                            mesh.topology.uvs.push(t);
                            mesh.normals.push(n);
                            corners.insert(corner, next);
                            next
                        }));
                    }
                    for i in 1..face.len() - 1 {
                        mesh.topology.indices.extend([face[0], face[i], face[i + 1]]);
                    }
                }
                _ => {} // names, groups and materials do not matter here
            }
            Ok(())
        };
        read().with_context(|| format!("line {}", number + 1))
    })?;
    ensure!(!mesh.topology.indices.is_empty(), "the file has no faces");
    Ok(mesh)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SQUARE: &str = "v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nvt 0 0\nvt 1 1 0\nvn 0 0 1 # up\n";

    #[test]
    fn polygons_become_triangles_and_corners_are_shared() {
        let m = parse(&format!(
            "mtllib x.mtl\n{SQUARE}f 1/1/1 2/1/1 3/2/1 4/2/1\nf 1/1/1 2/1/1 2/2/1\n"
        ))
        .unwrap();
        assert_eq!(m.topology.indices, [0, 1, 2, 0, 2, 3, 0, 1, 4]);
        assert_eq!(m.positions.len(), 5);
        assert_eq!(m.topology.uvs[0], [0.0, 1.0]);
        assert_eq!(m.topology.uvs[2], [1.0, 0.0]);
        let backwards = parse(&format!("{SQUARE}f -4/-2/-1 -3/-2/-1 -2/-1/-1\n")).unwrap();
        assert_eq!(backwards.positions, [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0]]);
    }

    #[test]
    fn problems_name_the_line() {
        for (line, message) in [
            ("f 1/1/1 2/1/1", "a face needs at least 3 corners"),
            ("f 1/1/1 2/1/1 9/1/1", "index 9 does not exist"),
            ("f 1/1/1 2/1/1 0/1/1", "index 0 does not exist"),
            ("f 1 2 3", "\"1\" needs a position, UV and normal, as in 1/1/1"),
            ("f 1//1 2//1 3//1", "\"1//1\" is missing its UV or normal"),
            ("v 1 two 3", "\"two\" is not a number"),
        ] {
            let e = format!("{:#}", parse(&format!("{SQUARE}{line}\n")).err().unwrap());
            assert!(e.starts_with(&format!("line 8: {message}")), "{e}");
        }
        assert_eq!(parse(SQUARE).err().unwrap().to_string(), "the file has no faces");
    }
}
