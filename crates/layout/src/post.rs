//! Post-processing, line for line as the Python package (`v4_layout.py`) does it in numpy float32: score threshold,
//! reading order from the relation and successor logits (PaddleX's V4 decoding, Apache-2.0), rectangle NMS, the
//! official drop of a page-sized image box, sort by reading order, +0.5 px shift in the 800 x 800 frame, integer
//! coordinates.

use crate::{Detection, LABELS, S};

const Q: usize = 300; // object queries

/// The network's outputs for one page (batch 1).
pub struct RawOutputs {
    /// detection rows [M, 10]: class, score, four corners
    pub det: Vec<f32>,
    /// rows of each page [N]
    pub num: Vec<i32>,
    /// query index of each row [N, 300]
    pub qi: Vec<i64>,
    /// pairwise reading-order relation logits [N, 300, 300]
    pub rel: Vec<f32>,
    /// successor logits [N, 300, 300]
    pub roor: Vec<f32>,
}

pub fn postprocess(raw: &RawOutputs, h: usize, w: usize, conf: f32) -> Vec<Detection> {
    let n = raw.num[0] as usize;
    let d = &raw.det[..n * 10];
    let sel: Vec<usize> = (0..n)
        .filter(|&i| d[i * 10 + 1] > conf && d[i * 10] > -1.0)
        .collect();
    let q: Vec<i64> = sel.iter().map(|&i| raw.qi[i]).collect();
    let mut uq = q.clone();
    uq.sort_unstable();
    uq.dedup();
    let m = uq.len();
    let sub = |a: &[f32]| -> Vec<f32> {
        let mut v = Vec::with_capacity(m * m);
        for &i in &uq {
            for &j in &uq {
                v.push(a[i as usize * Q + j as usize]);
            }
        }
        v
    };
    let rows: Vec<&[f32]> = sel.iter().map(|&i| &d[i * 10..i * 10 + 10]).collect();
    model_boxes(&rows, &q, &uq, &sub(&raw.rel), &sub(&raw.roor), h, w)
}

fn model_boxes(
    rows: &[&[f32]],
    q: &[i64],
    uq: &[i64],
    rel: &[f32],
    roor: &[f32],
    h: usize,
    w: usize,
) -> Vec<Detection> {
    if rows.is_empty() {
        return vec![];
    }
    let ox = (0.5 * w as f64 / S as f64) as f32;
    let oy = (0.5 * h as f64 / S as f64) as f32;
    let cls: Vec<i64> = rows.iter().map(|r| r[0] as i64).collect();
    let score: Vec<f32> = rows.iter().map(|r| r[1]).collect();
    let quad: Vec<[[f32; 2]; 4]> = rows
        .iter()
        .map(|r| [0, 1, 2, 3].map(|p| [r[2 + 2 * p] + ox, r[3 + 2 * p] + oy]))
        .collect();
    let bx: Vec<[f32; 4]> = quad
        .iter()
        .map(|qd| {
            let (mut x1, mut y1, mut x2, mut y2) = (qd[0][0], qd[0][1], qd[0][0], qd[0][1]);
            for p in &qd[1..] {
                x1 = x1.min(p[0]);
                y1 = y1.min(p[1]);
                x2 = x2.max(p[0]);
                y2 = y2.max(p[1]);
            }
            [x1, y1, x2, y2]
        })
        .collect();
    let order: Vec<usize> = if uq.len() > 1 {
        let pos = reading_order(rel, roor, uq.len());
        q.iter()
            .map(|v| pos[uq.binary_search(v).unwrap()])
            .collect()
    } else {
        vec![0; rows.len()]
    };
    let mut keep = nms(&cls, &score, &bx);
    if keep.len() > 1 && keep.iter().any(|&i| cls[i] == 14) {
        // the official drop of a page-sized image box (numpy compares in float32)
        let thr = if w > h { 0.82 } else { 0.93 };
        let lim = (thr * w as f64 * h as f64) as f32;
        let big = |i: usize| cls[i] == 14 && (bx[i][2] - bx[i][0]) * (bx[i][3] - bx[i][1]) > lim;
        if !keep.iter().all(|&i| big(i)) {
            keep.retain(|&i| !big(i));
        }
    }
    keep.sort_by_key(|&i| order[i]); // stable: ties keep the NMS order
    keep.iter()
        .enumerate()
        .map(|(k, &i)| {
            let [x1, y1, x2, y2] = bx[i];
            let r = |v: f32| v.round_ties_even() as i64;
            Detection {
                read_index: k + 1,
                class: cls[i],
                class_name: LABELS.get(cls[i] as usize).copied().unwrap_or("unknown"),
                conf: score[i],
                bbox: [
                    r(x1).max(0),
                    r(y1).max(0),
                    r(x2).min(w as i64),
                    r(y2).min(h as i64),
                ],
                quad: quad[i].map(|p| p.map(round1)),
            }
        })
        .collect()
}

/// Python's round(float(v), 1) for a float32 value (v * 10 is exact in float64 for page coordinates).
fn round1(v: f32) -> f64 {
    (v as f64 * 10.0).round_ties_even() / 10.0
}

fn nms(cls: &[i64], score: &[f32], bx: &[[f32; 4]]) -> Vec<usize> {
    let area = |b: &[f32; 4]| (b[2] - b[0]) * (b[3] - b[1]);
    let mut idx: Vec<usize> = (0..score.len()).collect();
    idx.sort_by(|&a, &b| score[b].partial_cmp(&score[a]).unwrap());
    let mut keep = vec![];
    while !idx.is_empty() {
        let i = idx.remove(0);
        keep.push(i);
        let b = bx[i];
        let ai = area(&b);
        idx.retain(|&j| {
            let o = bx[j];
            let x1 = b[0].max(o[0]);
            let y1 = b[1].max(o[1]);
            let x2 = b[2].min(o[2]);
            let y2 = b[3].min(o[3]);
            let inter = (x2 - x1).max(0.0) * (y2 - y1).max(0.0);
            let iou = inter / (ai + area(&o) - inter + 1e-9f32);
            iou <= if cls[j] == cls[i] { 0.6f32 } else { 0.98f32 }
        });
    }
    keep
}

/// Rank of each unique query in reading order (PaddleX's V4 decoding: successor edges -> DAG -> components, ordered
/// by the relation votes).
fn reading_order(rel: &[f32], roor: &[f32], n: usize) -> Vec<usize> {
    let mut edges: Vec<((usize, usize), f64)> = vec![];
    for i in 0..n {
        for j in 0..n {
            if i != j && roor[i * n + j] > 0.0 {
                edges.push(((i, j), roor[i * n + j] as f64));
            }
        }
    }
    let dag = remove_cycles(n, edges);
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(parent: &mut [usize], mut x: usize) -> usize {
        while parent[x] != x {
            parent[x] = parent[parent[x]];
            x = parent[x];
        }
        x
    }
    for &(i, j) in &dag {
        let rj = find(&mut parent, j); // Python evaluates the right-hand side first
        let ri = find(&mut parent, i);
        parent[ri] = rj;
    }
    let mut comps: Vec<(usize, Vec<usize>)> = vec![];
    for i in 0..n {
        let r = find(&mut parent, i);
        match comps.iter_mut().find(|c| c.0 == r) {
            Some(c) => c.1.push(i),
            None => comps.push((r, vec![i])),
        }
    }
    let mut sc = vec![0f32; n * n];
    for i in 0..n {
        for j in 0..n {
            if i != j {
                let r = rel[i * n + j];
                let a = (-r.abs()).exp();
                sc[i * n + j] = if r >= 0.0 {
                    1.0 / (1.0 + a)
                } else {
                    a / (1.0 + a)
                };
            }
        }
    }
    let mut votes = sc[..n].to_vec(); // column sums, row by row (numpy's sum(0))
    for i in 1..n {
        for j in 0..n {
            votes[j] += sc[i * n + j];
        }
    }
    let mut seqs: Vec<(f64, Vec<usize>)> = vec![];
    for (_, comp) in &comps {
        let seq = if comp.len() > 1 {
            let mut indeg = vec![0usize; n];
            let mut g: Vec<Vec<usize>> = vec![vec![]; n];
            for &(i, j) in &dag {
                if comp.contains(&i) && comp.contains(&j) {
                    g[i].push(j);
                    indeg[j] += 1;
                }
            }
            let mut cand: Vec<usize> = comp.iter().copied().filter(|&c| indeg[c] == 0).collect();
            let mut seq = vec![];
            while !cand.is_empty() {
                let key = |c: usize| {
                    let mut s = 0f32;
                    for &o in &cand {
                        if o != c {
                            s += sc[c * n + o];
                        }
                    }
                    s
                };
                let (mut best, mut best_s) = (cand[0], key(cand[0]));
                for &c in &cand[1..] {
                    let s = key(c);
                    if s > best_s || (s == best_s && c < best) {
                        best = c;
                        best_s = s;
                    }
                }
                cand.remove(cand.iter().position(|&c| c == best).unwrap());
                seq.push(best);
                for &u in &g[best] {
                    indeg[u] -= 1;
                    if indeg[u] == 0 {
                        cand.push(u);
                    }
                }
            }
            seq
        } else {
            comp.clone()
        };
        let v: Vec<f32> = comp.iter().map(|&c| votes[c]).collect();
        seqs.push(((pairwise_sum(&v) / v.len() as f32) as f64, seq));
    }
    seqs.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    let mut pos = vec![0usize; n];
    for (rank, &node) in seqs.iter().flat_map(|s| s.1.iter()).enumerate() {
        pos[node] = rank;
    }
    pos
}

/// Successor edges with the weakest edge of each cycle removed until none is left (depth-first, in edge order).
fn remove_cycles(n: usize, mut edges: Vec<((usize, usize), f64)>) -> Vec<(usize, usize)> {
    fn dfs(
        v: usize,
        g: &[Vec<usize>],
        seen: &mut [bool],
        stack: &mut [bool],
        path: &mut Vec<usize>,
    ) -> Option<Vec<usize>> {
        seen[v] = true;
        stack[v] = true;
        path.push(v);
        for &u in &g[v] {
            if !seen[u] {
                if let Some(r) = dfs(u, g, seen, stack, path) {
                    return Some(r);
                }
            } else if stack[u] {
                let p = path.iter().position(|&x| x == u).unwrap();
                return Some(path[p..].to_vec());
            }
        }
        path.pop();
        stack[v] = false;
        None
    }
    loop {
        let mut g: Vec<Vec<usize>> = vec![vec![]; n];
        for &((i, j), _) in &edges {
            g[i].push(j);
        }
        let (mut seen, mut stack) = (vec![false; n], vec![false; n]);
        let mut cycle = None;
        for v in 0..n {
            if !seen[v] {
                cycle = dfs(v, &g, &mut seen, &mut stack, &mut vec![]);
                if cycle.is_some() {
                    break;
                }
            }
        }
        let Some(c) = cycle else {
            return edges.into_iter().map(|(e, _)| e).collect();
        };
        let mut weakest: Option<(usize, f64)> = None;
        for k in 0..c.len() {
            let e = (c[k], c[(k + 1) % c.len()]);
            if let Some(p) = edges.iter().position(|&(x, _)| x == e) {
                if weakest.map_or(true, |(_, wgt)| edges[p].1 < wgt) {
                    weakest = Some((p, edges[p].1));
                }
            }
        }
        edges.remove(weakest.unwrap().0);
    }
}

/// numpy's float32 pairwise summation (np.mean of a float32 array).
fn pairwise_sum(a: &[f32]) -> f32 {
    let n = a.len();
    if n < 8 {
        let mut r = 0f32;
        for &v in a {
            r += v;
        }
        r
    } else if n <= 128 {
        let mut r = [0f32; 8];
        r.copy_from_slice(&a[..8]);
        let mut i = 8;
        while i < n - n % 8 {
            for j in 0..8 {
                r[j] += a[i + j];
            }
            i += 8;
        }
        let mut res = ((r[0] + r[1]) + (r[2] + r[3])) + ((r[4] + r[5]) + (r[6] + r[7]));
        while i < n {
            res += a[i];
            i += 1;
        }
        res
    } else {
        let mut n2 = n / 2;
        n2 -= n2 % 8;
        pairwise_sum(&a[..n2]) + pairwise_sum(&a[n2..])
    }
}
