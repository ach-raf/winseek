//! The model's input: a cubic resize of the page to 800 x 800 as OpenCV 4.10 computes `cv2.resize(INTER_CUBIC)` on
//! 8-bit images by default (through Intel IPP): float32 weights of the a = -0.75 cubic kernel at OpenCV's sample
//! positions, the vertical pass first, fused multiply-adds, rounding half to even. On the pages we checked this gives
//! OpenCV's output for all but about 0.01% of the values (off by one where they differ); IPP's own code is not
//! public, and its result also changes slightly between CPU generations.

pub const S: usize = 800;

/// Source index of each of the four taps and their weights, per destination index.
fn taps(n_src: usize, n_dst: usize) -> Vec<([usize; 4], [f32; 4])> {
    const A: f32 = -0.75;
    let scale = 1.0 / (n_dst as f64 / n_src as f64);
    (0..n_dst)
        .map(|d| {
            let f = ((d as f64 + 0.5) * scale - 0.5) as f32;
            let s = f.floor();
            let x = f - s;
            let c0 = ((A * (x + 1.0) - 5.0 * A) * (x + 1.0) + 8.0 * A) * (x + 1.0) - 4.0 * A;
            let c1 = ((A + 2.0) * x - (A + 3.0)) * x * x + 1.0;
            let c2 = ((A + 2.0) * (1.0 - x) - (A + 3.0)) * (1.0 - x) * (1.0 - x) + 1.0;
            let c3 = 1.0 - c0 - c1 - c2;
            let s = s as i64;
            let idx = [0, 1, 2, 3].map(|k| (s - 1 + k).clamp(0, n_src as i64 - 1) as usize);
            (idx, [c0, c1, c2, c3])
        })
        .collect()
}

/// RGB page (row-major, 3 bytes a pixel, `h` x `w`) -> RGB 800 x 800.
pub fn resize_rgb(rgb: &[u8], h: usize, w: usize) -> Vec<u8> {
    let ty = taps(h, S);
    let tx = taps(w, S);
    let row = w * 3;
    // vertical pass: [S][w][3] float32
    let mut mid = vec![0f32; S * row];
    for (dy, (iy, b)) in ty.iter().enumerate() {
        let rows = iy.map(|y| &rgb[y * row..(y + 1) * row]);
        let out = &mut mid[dy * row..(dy + 1) * row];
        for (x, o) in out.iter_mut().enumerate() {
            let mut t = rows[0][x] as f32 * b[0];
            t = (rows[1][x] as f32).mul_add(b[1], t);
            t = (rows[2][x] as f32).mul_add(b[2], t);
            *o = (rows[3][x] as f32).mul_add(b[3], t);
        }
    }
    // horizontal pass, then round half to even and saturate
    let mut out = vec![0u8; S * S * 3];
    for dy in 0..S {
        let src = &mid[dy * row..(dy + 1) * row];
        let dst = &mut out[dy * S * 3..(dy + 1) * S * 3];
        for (dx, (ix, a)) in tx.iter().enumerate() {
            for c in 0..3 {
                let mut t = src[ix[0] * 3 + c] * a[0];
                t = src[ix[1] * 3 + c].mul_add(a[1], t);
                t = src[ix[2] * 3 + c].mul_add(a[2], t);
                t = src[ix[3] * 3 + c].mul_add(a[3], t);
                dst[dx * 3 + c] = t.round_ties_even().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

/// RGB 800 x 800 -> the network's image tensor: NCHW float32, values / 255 (multiplied by float32(1 / 255), as the
/// Python package does).
pub fn to_tensor(rgb800: &[u8]) -> Vec<f32> {
    let k = (1.0f64 / 255.0) as f32;
    let mut x = vec![0f32; 3 * S * S];
    for (p, px) in rgb800.chunks_exact(3).enumerate() {
        for c in 0..3 {
            x[c * S * S + p] = px[c] as f32 * k;
        }
    }
    x
}
