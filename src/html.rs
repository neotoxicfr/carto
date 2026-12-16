//! `carto html`: a visual map in one self-contained page (no script, font or picture loaded from elsewhere):
//! the blocks as circles sized by their lines, the links between them, a click for a block's files and most
//! called definitions. The layout is computed here, the page only draws it.

use std::collections::HashMap;
use std::fmt::Write;

use rusqlite::Connection;

use crate::community;

/// Blocks drawn at most; the smaller ones are counted in the title, listed in `carto report`.
const MAX_BLOCKS: usize = 120;

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '<' => o.push_str("\\u003c"),
            '>' => o.push_str("\\u003e"),
            '&' => o.push_str("\\u0026"),
            c if (c as u32) < 0x20 => {
                let _ = write!(o, "\\u{:04x}", c as u32);
            }
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// Force-directed layout (Fruchterman-Reingold), deterministic: start on a circle, 300 rounds.
fn layout(n: usize, edges: &[(usize, usize, f64)], radius: &[f64]) -> Vec<(f64, f64)> {
    let size = 1000.0;
    let mut p: Vec<(f64, f64)> = (0..n)
        .map(|i| {
            let a = i as f64 / n.max(1) as f64 * std::f64::consts::TAU;
            (
                size / 2.0 + a.cos() * size / 3.0,
                size / 2.0 + a.sin() * size / 3.0,
            )
        })
        .collect();
    let k = (size * size / n.max(1) as f64).sqrt() * 0.6;
    let wmax = edges.iter().map(|e| e.2).fold(1.0, f64::max);
    for round in 0..300 {
        let t = size / 10.0 * (1.0 - round as f64 / 300.0) + 1.0;
        let mut d = vec![(0.0f64, 0.0f64); n];
        for i in 0..n {
            for j in i + 1..n {
                let (dx, dy) = (p[i].0 - p[j].0, p[i].1 - p[j].1);
                let dist = (dx * dx + dy * dy).sqrt().max(0.01);
                let f = k * k / dist
                    + if dist < radius[i] + radius[j] + 8.0 {
                        k
                    } else {
                        0.0
                    };
                d[i].0 += dx / dist * f;
                d[i].1 += dy / dist * f;
                d[j].0 -= dx / dist * f;
                d[j].1 -= dy / dist * f;
            }
        }
        for &(a, b, w) in edges {
            let (dx, dy) = (p[a].0 - p[b].0, p[a].1 - p[b].1);
            let dist = (dx * dx + dy * dy).sqrt().max(0.01);
            let f = dist * dist / k * (0.2 + w / wmax);
            d[a].0 -= dx / dist * f;
            d[a].1 -= dy / dist * f;
            d[b].0 += dx / dist * f;
            d[b].1 += dy / dist * f;
        }
        for i in 0..n {
            let len = (d[i].0 * d[i].0 + d[i].1 * d[i].1).sqrt().max(0.01);
            p[i].0 += d[i].0 / len * len.min(t);
            p[i].1 += d[i].1 / len * len.min(t);
            // a pull to the centre keeps unlinked blocks in view
            p[i].0 += (size / 2.0 - p[i].0) * 0.01;
            p[i].1 += (size / 2.0 - p[i].1) * 0.01;
        }
    }
    // then no two circles overlap
    for _ in 0..300 {
        let mut moved = false;
        for i in 0..n {
            for j in i + 1..n {
                let (dx, dy) = (p[j].0 - p[i].0, p[j].1 - p[i].1);
                let dist = (dx * dx + dy * dy).sqrt().max(0.01);
                let gap = radius[i] + radius[j] + 6.0 - dist;
                if gap > 0.0 {
                    let (ux, uy) = (dx / dist, dy / dist);
                    p[i].0 -= ux * gap / 2.0;
                    p[i].1 -= uy * gap / 2.0;
                    p[j].0 += ux * gap / 2.0;
                    p[j].1 += uy * gap / 2.0;
                    moved = true;
                }
            }
        }
        if !moved {
            break;
        }
    }
    p
}

pub fn render(db: &Connection, title: &str) -> anyhow::Result<String> {
    let g = community::graph(db)?;
    let all = community::blocks(&g);
    let shown = all.len().min(MAX_BLOCKS);
    let blocks = &all[..shown];
    let block_of: HashMap<i64, usize> = blocks
        .iter()
        .enumerate()
        .flat_map(|(i, b)| b.files.iter().map(move |&f| (f, i)))
        .collect();
    let mut between: HashMap<(usize, usize), f64> = HashMap::new();
    for (&(a, b), &w) in &g.weights {
        if let (Some(&x), Some(&y)) = (block_of.get(&a), block_of.get(&b))
            && x != y
        {
            *between.entry((x.min(y), x.max(y))).or_default() += w;
        }
    }
    let mut edges: Vec<(usize, usize, f64)> =
        between.into_iter().map(|((a, b), w)| (a, b, w)).collect();
    edges.sort_by(|x, y| (x.0, x.1).cmp(&(y.0, y.1)));
    let lmax = blocks.iter().map(|b| b.lines).max().unwrap_or(1) as f64;
    let radius: Vec<f64> = blocks
        .iter()
        .map(|b| 6.0 + 60.0 * (b.lines as f64 / lmax).sqrt())
        .collect();
    let pos = layout(blocks.len(), &edges, &radius);

    // the most called definitions of each block
    let mut top: HashMap<i64, Vec<(String, i64, i64)>> = HashMap::new();
    let mut q = db.prepare(
        "select s.file, s.name, s.line, count(distinct e.src_file) n from edges e join symbols s on s.id = e.dst \
         where e.conf != 'ambiguous' and not s.test group by s.id having n > 1 order by n desc",
    )?;
    let mut rows = q.query([])?;
    while let Some(r) = rows.next()? {
        top.entry(r.get(0)?)
            .or_default()
            .push((r.get(1)?, r.get(2)?, r.get(3)?));
    }

    let mut data = String::from("{\"blocks\":[");
    for (i, b) in blocks.iter().enumerate() {
        let mut files: Vec<&i64> = b.files.iter().collect();
        files.sort_by(|x, y| g.files[y].1.cmp(&g.files[x].1));
        let gf = &g.files;
        let mut defs: Vec<(String, &str, i64, i64)> = b
            .files
            .iter()
            .flat_map(|f| {
                top.get(f)
                    .into_iter()
                    .flatten()
                    .map(move |(n, l, c)| (n.clone(), gf[f].0.as_str(), *l, *c))
            })
            .collect();
        defs.sort_by(|x, y| y.3.cmp(&x.3));
        let fl: Vec<String> = files
            .iter()
            .map(|f| format!("[{},{}]", esc(&g.files[f].0), g.files[f].1))
            .collect();
        let dl: Vec<String> = defs
            .iter()
            .take(12)
            .map(|d| format!("[{},{},{},{}]", esc(&d.0), esc(d.1), d.2, d.3))
            .collect();
        if i > 0 {
            data.push(',');
        }
        write!(
            data,
            "{{\"name\":{},\"lines\":{},\"x\":{:.1},\"y\":{:.1},\"r\":{:.1},\"files\":[{}],\"defs\":[{}]}}",
            esc(&b.name),
            b.lines,
            pos[i].0,
            pos[i].1,
            radius[i],
            fl.join(","),
            dl.join(",")
        )?;
    }
    data.push_str("],\"edges\":[");
    let el: Vec<String> = edges
        .iter()
        .map(|e| format!("[{},{},{}]", e.0, e.1, e.2))
        .collect();
    data.push_str(&el.join(","));
    data.push_str("]}");
    let hidden = all.len() - shown;
    let note = if hidden > 0 {
        format!(" ({hidden} smaller blocks not drawn: see `carto report`)")
    } else {
        String::new()
    };
    Ok(PAGE
        .replace("{{title}}", &title.replace(['<', '>', '&'], ""))
        .replace(
            "{{note}}",
            &format!("{} blocks, {} files{note}", all.len(), g.files.len()),
        )
        .replace("{{data}}", &data))
}

const PAGE: &str = r##"<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Code map: {{title}}</title>
<style>
:root{color-scheme:light dark;--bg:#fafafa;--fg:#1c1c1e;--mute:#6b6b70;--line:#c7c7cc;--node:#4f6bed;--hi:#e8590c;--panel:#fff}
@media (prefers-color-scheme:dark){:root{--bg:#161618;--fg:#ececef;--mute:#9a9aa1;--line:#3a3a40;--node:#7b93ff;--hi:#ff8a3d;--panel:#1f1f23}}
*{box-sizing:border-box}body{margin:0;font:14px/1.45 system-ui,-apple-system,"Segoe UI",sans-serif;background:var(--bg);color:var(--fg);display:flex;height:100vh}
main{flex:1;position:relative;overflow:hidden}header{position:absolute;top:12px;left:16px;right:16px;display:flex;gap:12px;align-items:center;pointer-events:none}
h1{font-size:16px;margin:0}header span{color:var(--mute)}input{pointer-events:auto;margin-left:auto;padding:6px 10px;border:1px solid var(--line);border-radius:6px;background:var(--panel);color:var(--fg);min-width:220px}
svg{width:100%;height:100%;cursor:grab}line{stroke:var(--node)}circle{fill:var(--node);fill-opacity:.75;stroke:var(--bg);stroke-width:1.5;cursor:pointer}
circle.on{fill:var(--hi);fill-opacity:1}circle.dim{fill-opacity:.15}text{font-size:11px;fill:var(--fg);pointer-events:none;text-anchor:middle}
aside{width:380px;border-left:1px solid var(--line);background:var(--panel);overflow:auto;padding:16px}aside h2{font-size:15px;margin:0 0 4px;word-break:break-all}
aside h3{font-size:12px;text-transform:uppercase;letter-spacing:.04em;color:var(--mute);margin:16px 0 6px}aside ol{margin:0;padding-left:18px}aside li{word-break:break-all}
small{color:var(--mute)}code{font:12px ui-monospace,"Cascadia Mono",monospace}
</style></head><body>
<main><header><h1>{{title}}</h1><span>{{note}}</span><input id="q" placeholder="Find a file or block" aria-label="Find a file or block"></header>
<svg id="map" viewBox="0 0 1000 1000" role="img" aria-label="Blocks of the code and the links between them"></svg></main>
<aside id="side"><h2>Code map</h2><p><small>Each circle is a block: files that call each other more than the rest, sized by lines.
Lines between circles are calls from one block to another. Click a circle for its files and its most called definitions;
drag to move, wheel to zoom.</small></p></aside>
<script>
const D={{data}};
const svg=document.getElementById('map'),side=document.getElementById('side'),NS='http://www.w3.org/2000/svg';
const g=document.createElementNS(NS,'g');svg.appendChild(g);
const wmax=Math.max(1,...D.edges.map(e=>e[2]));
for(const [a,b,w] of D.edges){const l=document.createElementNS(NS,'line');const A=D.blocks[a],B=D.blocks[b];
l.setAttribute('x1',A.x);l.setAttribute('y1',A.y);l.setAttribute('x2',B.x);l.setAttribute('y2',B.y);
l.setAttribute('stroke-width',(0.5+4*Math.sqrt(w/wmax)).toFixed(2));l.setAttribute('stroke-opacity',(0.15+0.5*Math.sqrt(w/wmax)).toFixed(2));g.appendChild(l)}
const circles=D.blocks.map((b,i)=>{const c=document.createElementNS(NS,'circle');c.setAttribute('cx',b.x);c.setAttribute('cy',b.y);c.setAttribute('r',b.r);
const t=document.createElementNS(NS,'title');t.textContent=b.name+' — '+b.lines+' lines';c.appendChild(t);c.addEventListener('click',e=>{e.stopPropagation();show(i)});g.appendChild(c);
if(b.r>18){const tx=document.createElementNS(NS,'text');tx.setAttribute('x',b.x);tx.setAttribute('y',b.y+b.r+12);tx.textContent=b.name.split(' ')[0].replace(/\/$/,'').split('/').slice(-2).join('/');g.appendChild(tx)}return c});
function el(tag,text){const e=document.createElement(tag);if(text!==undefined)e.textContent=text;return e}
function show(i){const b=D.blocks[i];circles.forEach((c,j)=>c.classList.toggle('on',j===i));side.replaceChildren();
side.appendChild(el('h2',b.name));side.appendChild(el('small',b.files.length+' files, '+b.lines+' lines'));
if(b.defs.length){side.appendChild(el('h3','Most called'));const ol=el('ol');for(const [n,p,l,c] of b.defs){const li=el('li');const code=el('code',n);li.appendChild(code);
li.appendChild(el('small',' '+p+':'+l+' — '+c+' files'));ol.appendChild(li)}side.appendChild(ol)}
const links=D.edges.filter(e=>e[0]===i||e[1]===i).sort((x,y)=>y[2]-x[2]).slice(0,8);
if(links.length){side.appendChild(el('h3','Linked blocks'));const ol=el('ol');for(const e of links){const o=e[0]===i?e[1]:e[0];const li=el('li',D.blocks[o].name);
li.appendChild(el('small',' — '+e[2]+' links'));li.style.cursor='pointer';li.onclick=()=>show(o);ol.appendChild(li)}side.appendChild(ol)}
side.appendChild(el('h3','Files'));const ol=el('ol');for(const [p,l] of b.files.slice(0,200)){const li=el('li',p);li.appendChild(el('small',' '+l));ol.appendChild(li)}
side.appendChild(ol);if(b.files.length>200)side.appendChild(el('small','and '+(b.files.length-200)+' more'))}
document.getElementById('q').addEventListener('input',e=>{const q=e.target.value.toLowerCase();
circles.forEach((c,i)=>{const b=D.blocks[i];const hit=!q||b.name.toLowerCase().includes(q)||b.files.some(f=>f[0].toLowerCase().includes(q));c.classList.toggle('dim',!hit)})});
let vb=[0,0,1000,1000],drag=null;const set=()=>svg.setAttribute('viewBox',vb.join(' '));
svg.addEventListener('wheel',e=>{e.preventDefault();const s=e.deltaY>0?1.15:1/1.15;const r=svg.getBoundingClientRect();
const mx=vb[0]+(e.clientX-r.left)/r.width*vb[2],my=vb[1]+(e.clientY-r.top)/r.height*vb[3];vb=[mx-(mx-vb[0])*s,my-(my-vb[1])*s,vb[2]*s,vb[3]*s];set()},{passive:false});
svg.addEventListener('pointerdown',e=>{drag=[e.clientX,e.clientY,vb[0],vb[1]]});addEventListener('pointerup',()=>drag=null);
addEventListener('pointermove',e=>{if(!drag)return;const r=svg.getBoundingClientRect();vb[0]=drag[2]-(e.clientX-drag[0])/r.width*vb[2];vb[1]=drag[3]-(e.clientY-drag[1])/r.height*vb[3];set()});
</script></body></html>
"##;
