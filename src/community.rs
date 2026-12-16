//! Blocks: groups of files that call each other more than they call the rest (Louvain on the file graph), and
//! cycles between folders.

use std::collections::HashMap;

use rusqlite::Connection;

pub struct Block {
    pub name: String,
    pub files: Vec<i64>,
    pub lines: i64,
}

pub struct Graph {
    /// File id -> path and lines, production files only.
    pub files: HashMap<i64, (String, i64)>,
    /// (file a, file b) -> links, a != b, both directions summed.
    pub weights: HashMap<(i64, i64), f64>,
}

/// The file graph from the trusted links, tests and skipped files left out.
pub fn graph(db: &Connection) -> anyhow::Result<Graph> {
    let mut files = HashMap::new();
    let mut q =
        db.prepare("select id, path, lines from files where not test and skipped is null")?;
    let mut rows = q.query([])?;
    while let Some(r) = rows.next()? {
        files.insert(r.get(0)?, (r.get(1)?, r.get(2)?));
    }
    let mut weights: HashMap<(i64, i64), f64> = HashMap::new();
    let mut q = db.prepare(
        "select e.src_file, s.file, count(*) from edges e join symbols s on s.id = e.dst \
         where e.conf != 'ambiguous' and e.src_file != s.file group by e.src_file, s.file",
    )?;
    let mut rows = q.query([])?;
    while let Some(r) = rows.next()? {
        let (a, b, w): (i64, i64, f64) = (r.get(0)?, r.get(1)?, r.get(2)?);
        if files.contains_key(&a) && files.contains_key(&b) {
            *weights.entry((a.min(b), a.max(b))).or_default() += w;
        }
    }
    Ok(Graph { files, weights })
}

/// Louvain community detection; returns each node's community, numbered from 0.
pub fn louvain(n: usize, edges: &[(usize, usize, f64)]) -> Vec<usize> {
    let mut adj: Vec<HashMap<usize, f64>> = vec![HashMap::new(); n];
    for &(a, b, w) in edges {
        *adj[a].entry(b).or_default() += w;
        *adj[b].entry(a).or_default() += w;
    }
    let mut of: Vec<usize> = (0..n).collect();
    loop {
        let comm = one_level(&adj);
        let mut renum: HashMap<usize, usize> = HashMap::new();
        for &c in &comm {
            let k = renum.len();
            renum.entry(c).or_insert(k);
        }
        if renum.len() == adj.len() {
            return renumber(&of);
        }
        for o in &mut of {
            *o = renum[&comm[*o]];
        }
        let mut next: Vec<HashMap<usize, f64>> = vec![HashMap::new(); renum.len()];
        for (i, row) in adj.iter().enumerate() {
            for (&j, &w) in row {
                *next[renum[&comm[i]]].entry(renum[&comm[j]]).or_default() += w;
            }
        }
        adj = next;
    }
}

fn renumber(v: &[usize]) -> Vec<usize> {
    let mut m: HashMap<usize, usize> = HashMap::new();
    v.iter()
        .map(|&c| {
            let k = m.len();
            *m.entry(c).or_insert(k)
        })
        .collect()
}

/// One pass of moves: each node goes to the neighbouring community that raises modularity most.
fn one_level(adj: &[HashMap<usize, f64>]) -> Vec<usize> {
    let n = adj.len();
    let k: Vec<f64> = adj.iter().map(|r| r.values().sum()).collect();
    let m2: f64 = k.iter().sum();
    let mut comm: Vec<usize> = (0..n).collect();
    if m2 == 0.0 {
        return comm;
    }
    let mut tot = k.clone();
    let mut moved = true;
    let mut rounds = 0;
    while moved && rounds < 50 {
        moved = false;
        rounds += 1;
        for i in 0..n {
            let own = comm[i];
            let mut links: HashMap<usize, f64> = HashMap::new();
            for (&j, &w) in &adj[i] {
                if j != i {
                    *links.entry(comm[j]).or_default() += w;
                }
            }
            tot[own] -= k[i];
            let gain = |c: usize, l: f64| l - tot[c] * k[i] / m2;
            let mut best = (own, gain(own, links.get(&own).copied().unwrap_or(0.0)));
            let mut cands: Vec<_> = links.iter().collect();
            cands.sort_by_key(|(c, _)| **c);
            for (&c, &l) in cands {
                let g = gain(c, l);
                if g > best.1 + 1e-12 {
                    best = (c, g);
                }
            }
            tot[best.0] += k[i];
            if best.0 != own {
                comm[i] = best.0;
                moved = true;
            }
        }
    }
    comm
}

/// The blocks of a repository, largest first, named by the folder their files share.
pub fn blocks(g: &Graph) -> Vec<Block> {
    let mut ids: Vec<i64> = g.files.keys().copied().collect();
    ids.sort_by(|a, b| g.files[a].0.cmp(&g.files[b].0));
    let at: HashMap<i64, usize> = ids.iter().enumerate().map(|(i, &f)| (f, i)).collect();
    let mut edges: Vec<(usize, usize, f64)> = g
        .weights
        .iter()
        .map(|(&(a, b), &w)| (at[&a], at[&b], w))
        .collect();
    edges.sort_by(|x, y| (x.0, x.1).cmp(&(y.0, y.1)));
    let comm = louvain(ids.len(), &edges);
    let mut by: HashMap<usize, Vec<i64>> = HashMap::new();
    for (i, &c) in comm.iter().enumerate() {
        by.entry(c).or_default().push(ids[i]);
    }
    let mut out: Vec<Block> = by
        .into_values()
        .map(|files| {
            let lines = files.iter().map(|f| g.files[f].1).sum();
            let named: Vec<(&str, i64)> = files
                .iter()
                .map(|f| (g.files[f].0.as_str(), g.files[f].1))
                .collect();
            Block {
                name: name(&named),
                files,
                lines,
            }
        })
        .collect();
    out.sort_by(|a, b| b.lines.cmp(&a.lines).then(a.name.cmp(&b.name)));
    // two blocks in the same folder: told apart by their largest file
    let mut seen: HashMap<String, usize> = HashMap::new();
    for b in &out {
        *seen.entry(b.name.clone()).or_default() += 1;
    }
    for b in &mut out {
        if seen[&b.name] > 1 {
            let top = b
                .files
                .iter()
                .max_by_key(|f| g.files[f].1)
                .map(|f| g.files[f].0.rsplit('/').next().unwrap_or(""));
            b.name = format!("{} [{}]", b.name, top.unwrap_or(""));
        }
    }
    out
}

/// The deepest folder holding at least half of the lines, and how much lies elsewhere.
fn name(files: &[(&str, i64)]) -> String {
    let total: i64 = files.iter().map(|f| f.1).sum::<i64>().max(1);
    let mut under: HashMap<String, i64> = HashMap::new();
    for (p, n) in files {
        let parts: Vec<&str> = p.split('/').collect();
        for depth in 0..parts.len() {
            *under.entry(parts[..depth].join("/")).or_default() += n;
        }
    }
    let (dir, n) = under
        .iter()
        .filter(|(d, n)| **n * 2 > total || (d.is_empty() && **n * 2 >= total))
        .max_by(|a, b| {
            a.0.matches('/')
                .count()
                .cmp(&b.0.matches('/').count())
                .then(a.0.len().cmp(&b.0.len()))
                .then(b.0.cmp(a.0))
        })
        .map(|(d, &n)| (d.clone(), n))
        .unwrap_or_default();
    let dir = if dir.is_empty() { ".".to_owned() } else { dir };
    let rest = 100 - n * 100 / total;
    if rest > 0 {
        format!("{dir}/ (+{rest}% elsewhere)")
    } else {
        format!("{dir}/")
    }
}

/// Groups of folders that call each other round in a loop (more than one folder each), largest first.
pub fn folder_cycles(g: &Graph, db: &Connection) -> anyhow::Result<Vec<Vec<String>>> {
    let dir = |p: &str| {
        p.rsplit_once('/')
            .map_or(".".to_owned(), |(d, _)| d.to_owned())
    };
    let mut q = db.prepare(
        "select distinct e.src_file, s.file from edges e join symbols s on s.id = e.dst \
         where e.conf != 'ambiguous' and e.src_file != s.file",
    )?;
    let mut next: HashMap<String, Vec<String>> = HashMap::new();
    let mut rows = q.query([])?;
    while let Some(r) = rows.next()? {
        let (a, b): (i64, i64) = (r.get(0)?, r.get(1)?);
        let (Some(fa), Some(fb)) = (g.files.get(&a), g.files.get(&b)) else {
            continue;
        };
        let (da, db_) = (dir(&fa.0), dir(&fb.0));
        if da != db_ {
            next.entry(da).or_default().push(db_);
        }
    }
    for v in next.values_mut() {
        v.sort();
        v.dedup();
    }
    let mut nodes: Vec<String> = next
        .keys()
        .chain(next.values().flatten())
        .cloned()
        .collect();
    nodes.sort();
    nodes.dedup();
    let mut out: Vec<Vec<String>> = scc(&nodes, &next)
        .into_iter()
        .filter(|c| c.len() > 1)
        .collect();
    for c in &mut out {
        c.sort();
    }
    out.sort_by(|a, b| b.len().cmp(&a.len()).then(a.cmp(b)));
    Ok(out)
}

/// Strongly connected components (Tarjan, iterative).
fn scc(nodes: &[String], next: &HashMap<String, Vec<String>>) -> Vec<Vec<String>> {
    let at: HashMap<&str, usize> = nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.as_str(), i))
        .collect();
    let succ: Vec<Vec<usize>> = nodes
        .iter()
        .map(|n| {
            next.get(n)
                .into_iter()
                .flatten()
                .map(|m| at[m.as_str()])
                .collect()
        })
        .collect();
    let n = nodes.len();
    let (mut index, mut low, mut on) = (vec![usize::MAX; n], vec![0; n], vec![false; n]);
    let (mut stack, mut out, mut counter) = (Vec::new(), Vec::new(), 0);
    for start in 0..n {
        if index[start] != usize::MAX {
            continue;
        }
        let mut work = vec![(start, 0usize)];
        while let Some(top) = work.len().checked_sub(1) {
            let (v, i) = work[top];
            if i == 0 && index[v] == usize::MAX {
                index[v] = counter;
                low[v] = counter;
                counter += 1;
                stack.push(v);
                on[v] = true;
            }
            if i < succ[v].len() {
                let w = succ[v][i];
                work[top].1 += 1;
                if index[w] == usize::MAX {
                    work.push((w, 0));
                } else if on[w] {
                    low[v] = low[v].min(index[w]);
                }
                continue;
            }
            work.pop();
            if let Some(&(p, _)) = work.last() {
                low[p] = low[p].min(low[v]);
            }
            if low[v] == index[v] {
                let mut comp = Vec::new();
                while let Some(w) = stack.pop() {
                    on[w] = false;
                    comp.push(nodes[w].clone());
                    if w == v {
                        break;
                    }
                }
                out.push(comp);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_cliques_joined_by_one_edge() {
        let mut e = Vec::new();
        for (a, b) in [(0, 1), (0, 2), (1, 2), (3, 4), (3, 5), (4, 5)] {
            e.push((a, b, 5.0));
        }
        e.push((2, 3, 1.0));
        let c = louvain(6, &e);
        assert_eq!(c[0], c[1]);
        assert_eq!(c[1], c[2]);
        assert_eq!(c[3], c[4]);
        assert_eq!(c[4], c[5]);
        assert_ne!(c[0], c[3]);
    }

    #[test]
    fn names() {
        assert_eq!(name(&[("a/b/x.rs", 10), ("a/b/c/y.rs", 10)]), "a/b/");
        assert_eq!(
            name(&[("a/x.rs", 30), ("a/y.rs", 30), ("b/z.rs", 40)]),
            "a/ (+40% elsewhere)"
        );
        assert_eq!(
            name(&[("a/b/x.rs", 90), ("c/y.rs", 10)]),
            "a/b/ (+10% elsewhere)"
        );
    }

    #[test]
    fn cycles_need_two_nodes() {
        let nodes: Vec<String> = ["a", "b", "c"].iter().map(|s| s.to_string()).collect();
        let next: HashMap<String, Vec<String>> = [("a", vec!["b"]), ("b", vec!["a", "c"])]
            .iter()
            .map(|(k, v)| (k.to_string(), v.iter().map(|s| s.to_string()).collect()))
            .collect();
        let mut big: Vec<_> = scc(&nodes, &next)
            .into_iter()
            .filter(|c| c.len() > 1)
            .collect();
        big[0].sort();
        assert_eq!(big, vec![vec!["a".to_string(), "b".to_string()]]);
    }
}
