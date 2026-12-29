use crate::Packet;

/// Reorders triangles and vertices so that neighbours are stored together, which compresses better and
/// draws faster. The surface stays the same. Expects a sequence that passes [`crate::check_sequence`].
pub fn reorder(packets: &mut [Packet]) {
    let mut places: Vec<u32> = vec![];
    for p in packets {
        let vertices = p.positions.len();
        if let Some(t) = &mut p.topology {
            let indices = meshopt::optimize_vertex_cache(&t.indices, vertices);
            // Number vertices by first use. Those that no triangle uses go last.
            // The meshopt crate has a function for this, but version 0.7.0 loses unused vertices.
            places = vec![u32::MAX; vertices];
            let mut next = 0;
            for i in indices.iter().copied().chain(0..vertices as u32) {
                if places[i as usize] == u32::MAX {
                    places[i as usize] = next;
                    next += 1;
                }
            }
            t.indices = indices.iter().map(|i| places[*i as usize]).collect();
            t.uvs = moved(&t.uvs, &places);
        }
        p.positions = moved(&p.positions, &places);
        p.normals = moved(&p.normals, &places);
    }
}

fn moved<const N: usize>(values: &[[f32; N]], places: &[u32]) -> Vec<[f32; N]> {
    let mut out = vec![[0.0; N]; values.len()];
    for (value, place) in values.iter().zip(places) {
        out[*place as usize] = *value;
    }
    out
}
