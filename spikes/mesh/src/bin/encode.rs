//! Usage: encode <sequence.vols> <out.bin>. Packs a real capture's geometry with meshopt.
use mesh::Reader;

fn put(out: &mut Vec<u8>, s: &[u8]) { out.extend((s.len() as u32).to_le_bytes()); out.extend(s); }
fn floats<const N: usize>(b: &[u8]) -> Vec<[f32; N]> {
    b.chunks_exact(4 * N).map(|c| std::array::from_fn(|i| f32::from_le_bytes(c[i * 4..i * 4 + 4].try_into().unwrap()))).collect()
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let file = std::fs::read(&a[1]).unwrap();
    let (mut r, mut frames) = (Reader(&file), vec![]);
    while !r.0.is_empty() {
        let (_, size, key) = (r.u32(), r.u32(), r.bytes(1)[0]);
        let mut m = Reader(r.bytes(size));
        r.u32(); // trailing copy of the size
        let (pos, nrm) = (floats::<3>(m.stream()), floats::<3>(m.stream()));
        let rest = (key == 1).then(|| {
            let idx: Vec<u32> = m.stream().chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]]) as u32).collect();
            (idx, floats::<2>(m.stream()))
        });
        frames.push((pos, nrm, rest));
    }
    // One bounding cube for the whole clip, so the grid does not shimmer between frames.
    let all = || frames.iter().flat_map(|f| f.0.iter());
    let lo: [f32; 3] = std::array::from_fn(|i| all().map(|p| p[i]).fold(f32::MAX, f32::min));
    let size = (0..3).map(|i| all().map(|p| p[i]).fold(f32::MIN, f32::max) - lo[i]).fold(0.0, f32::max);

    let mut out = (frames.len() as u32).to_le_bytes().to_vec();
    let (mut packed, mut sizes, mut worst) = (0usize, [0usize; 4], 0f32);
    for (pos, nrm, rest) in &frames {
        out.extend((pos.len() as u32).to_le_bytes());
        out.extend((rest.as_ref().map_or(0, |r| r.0.len()) as u32).to_le_bytes());
        let q: Vec<[u16; 4]> = pos.iter().map(|p| {
            let v: [u16; 3] = std::array::from_fn(|i| ((p[i] - lo[i]) / size * 65535.0).round() as u16);
            for i in 0..3 { worst = worst.max((v[i] as f32 / 65535.0 * size + lo[i] - p[i]).abs()); }
            [v[0], v[1], v[2], 0]
        }).collect();
        let n4: Vec<[f32; 4]> = nrm.iter().map(|n| [n[0], n[1], n[2], 0.0]).collect();
        let n: Vec<[i8; 4]> = meshopt::encode_filter_oct(&n4, 8);
        let mut streams = vec![meshopt::encode_vertex_buffer(&q).unwrap(), meshopt::encode_vertex_buffer(&n).unwrap()];
        packed += pos.len() * 12;
        if let Some((idx, uv)) = rest {
            let t: Vec<[u16; 2]> = uv.iter().map(|t| t.map(|x| (x.clamp(0.0, 1.0) * 65535.0).round() as u16)).collect();
            streams.push(meshopt::encode_vertex_buffer(&t).unwrap());
            streams.push(meshopt::encode_index_buffer(idx, pos.len()).unwrap());
            packed += t.len() * 4 + idx.len() * 2;
        }
        for (i, s) in streams.iter().enumerate() { sizes[i] += s.len(); put(&mut out, s); }
    }
    std::fs::write(&a[2], &out).unwrap();
    let start = std::time::Instant::now();
    let h = mesh::decode_all(&out);
    eprintln!("raw {} | packed {} | meshopt {} bytes (positions, normals, uvs, indices = {:?})", file.len(), packed, out.len(), sizes);
    eprintln!("clip size {size:.3} units, worst position error {worst:.6} units; native decode+hash {:?}", start.elapsed());
    println!("{}", format!("{h:016x?}").replace("[", "[\"").replace("]", "\"]").replace(", ", "\", \""));
    std::fs::write(&a[3], mesh::normals(&out).iter().map(|x| *x as u8).collect::<Vec<_>>()).unwrap();
}
