//! Milestone 0, test 2: does meshopt decode correctly, and fast enough, in WASM?
//! The bundle is a list of frames: vertex count, index count, then length-prefixed
//! streams for positions, normals and, on keyframes, UVs and indices.
use wasm_bindgen::prelude::*;

pub struct Reader<'a>(pub &'a [u8]);
impl<'a> Reader<'a> {
    pub fn u32(&mut self) -> usize { u32::from_le_bytes(self.bytes(4).try_into().unwrap()) as usize }
    pub fn bytes(&mut self, n: usize) -> &'a [u8] { let (a, b) = self.0.split_at(n); self.0 = b; a }
    pub fn stream(&mut self) -> &'a [u8] { let n = self.u32(); self.bytes(n) }
}

pub fn hash(mut h: u64, bytes: &[u8]) -> u64 {
    for b in bytes { h = (h ^ *b as u64).wrapping_mul(0x100_0000_01b3); }
    h
}

/// Decodes one frame and returns its raw arrays.
pub fn decode(r: &mut Reader) -> (Vec<[u16; 4]>, Vec<[i8; 4]>, Vec<[u16; 2]>, Vec<u32>) {
    let (vertices, indices) = (r.u32(), r.u32());
    let positions = meshopt::decode_vertex_buffer(r.stream(), vertices).unwrap();
    let mut normals: Vec<[i8; 4]> = meshopt::decode_vertex_buffer(r.stream(), vertices).unwrap();
    meshopt::decode_filter_oct(&mut normals);
    if indices == 0 { return (positions, normals, vec![], vec![]); }
    let uvs = meshopt::decode_vertex_buffer(r.stream(), vertices).unwrap();
    (positions, normals, uvs, meshopt::decode_index_buffer(r.stream(), indices).unwrap())
}

fn flat<T, const N: usize>(v: &[[T; N]]) -> &[u8] {
    // Plain integer arrays have no padding, so viewing them as bytes is sound.
    unsafe { std::slice::from_raw_parts(v.as_ptr().cast(), size_of_val(v)) }
}

/// Decodes every frame. Returns one hash per stream: positions, normals, UVs, indices.
pub fn decode_all(bundle: &[u8]) -> [u64; 4] {
    let mut r = Reader(bundle);
    let mut h = [0xcbf2_9ce4_8422_2325; 4];
    for _ in 0..r.u32() {
        let (p, n, t, i) = decode(&mut r);
        h[0] = hash(h[0], flat(&p));
        h[1] = hash(h[1], flat(&n));
        h[2] = hash(h[2], flat(&t));
        for x in i { h[3] = hash(h[3], &x.to_le_bytes()); }
    }
    h
}

#[wasm_bindgen]
pub fn check(bundle: &[u8]) -> String { format!("{:016x?}", decode_all(bundle)) }

/// Every decoded normal, to measure how far two builds disagree.
#[wasm_bindgen]
pub fn normals(bundle: &[u8]) -> Vec<i8> {
    let mut r = Reader(bundle);
    (0..r.u32()).flat_map(|_| decode(&mut r).1).flatten().collect()
}

/// Decoding only, for timing.
#[wasm_bindgen]
pub fn decode_only(bundle: &[u8]) -> usize {
    let mut r = Reader(bundle);
    (0..r.u32()).map(|_| decode(&mut r).0.len()).sum()
}
