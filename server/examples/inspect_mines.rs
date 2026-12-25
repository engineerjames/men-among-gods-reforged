//! Diagnostic: prints mine-wall templates, live mine-wall counts per damage
//! stage, supporting beams, and pending/stale effect slots from a `.wsnap`.
//!
//! Usage: `cargo run -p server --example inspect_mines -- <path.wsnap>`
//! (export live data first with `world-snapshot export --output <file>`).

use server::valkey::snapshot::WorldSnapshot;
use std::collections::BTreeMap;

fn main() {
    let path = std::env::args().nth(1).unwrap();
    let s = WorldSnapshot::from_file(std::path::Path::new(&path)).unwrap();
    const MAPX: usize = 1024;

    println!("== item templates driver 25/26 or temp 453 ==");
    for (i, t) in s.item_templates.iter().enumerate() {
        if t.used != 0 && (t.driver == 26 || t.driver == 25 || i == 453) {
            println!(
                "tmpl {i}: {:?} driver={} data={:?} flags=0x{:x}",
                t.get_name(),
                t.driver,
                t.data,
                t.flags
            );
        }
    }

    println!("== live items by temp, for mine-related templates ==");
    let mut by_temp: BTreeMap<u16, (usize, u16, u16, u16, u16)> = BTreeMap::new();
    for it in s.items.iter() {
        if it.used == 0 {
            continue;
        }
        let t = &s.item_templates[it.temp as usize];
        let related = it.driver == 26 || t.driver == 26 || it.temp == 453 || {
            // replacement templates referenced by mine walls
            s.item_templates
                .iter()
                .any(|w| w.driver == 26 && w.data[0] as u16 == it.temp && it.temp != 0)
        };
        if !related {
            continue;
        }
        let e = by_temp
            .entry(it.temp)
            .or_insert((0, u16::MAX, u16::MAX, 0, 0));
        e.0 += 1;
        e.1 = e.1.min(it.x);
        e.2 = e.2.min(it.y);
        e.3 = e.3.max(it.x);
        e.4 = e.4.max(it.y);
    }
    for (t, (n, x0, y0, x1, y1)) in by_temp {
        println!(
            "temp {t} {:?}: count={n} bbox=({x0},{y0})-({x1},{y1})",
            s.item_templates[t as usize].get_name()
        );
    }

    println!("== driver-25 chains: live items by stage ==");
    // root template -> stage templates
    let roots: Vec<usize> = (0..s.item_templates.len())
        .filter(|&i| s.item_templates[i].driver == 25 && s.item_templates[i].data[3] != 0)
        .collect();
    for root in roots {
        let mut chain = vec![root];
        let mut cur = root;
        while s.item_templates[cur].driver == 25 {
            cur = s.item_templates[cur].data[0] as usize;
            chain.push(cur);
        }
        let mut line = format!("root {root} (hp {}):", s.item_templates[root].data[1]);
        let (mut x0, mut y0, mut x1, mut y1) = (u16::MAX, u16::MAX, 0u16, 0u16);
        for (stage, t) in chain.iter().enumerate() {
            let n = s
                .items
                .iter()
                .filter(|it| it.used != 0 && it.temp as usize == *t && it.carried == 0)
                .count();
            for it in s
                .items
                .iter()
                .filter(|it| it.used != 0 && it.temp as usize == *t && it.carried == 0)
            {
                x0 = x0.min(it.x);
                y0 = y0.min(it.y);
                x1 = x1.max(it.x);
                y1 = y1.max(it.y);
            }
            line += &format!(" s{stage}[{t}]={n}");
        }
        println!("{line}  bbox=({x0},{y0})-({x1},{y1})");
    }

    println!("== beams (temp 453) ==");
    for (i, it) in s.items.iter().enumerate() {
        if it.used != 0 && it.temp == 453 {
            println!(
                "item {i} at ({},{}) active={} carried={} on_map={}",
                it.x,
                it.y,
                it.active,
                it.carried,
                s.map[it.x as usize + it.y as usize * MAPX].it as usize == i
            );
        }
    }

    println!("== effects ==");
    let mut types: BTreeMap<u8, usize> = BTreeMap::new();
    for e in s.effects.iter() {
        if e.used != 0 {
            *types.entry(e.effect_type).or_default() += 1;
        }
    }
    println!("used effect types: {types:?}");
    for (i, e) in s.effects.iter().enumerate() {
        if e.used != 0 && e.effect_type == 10 {
            println!(
                "fx {i}: dur={} at ({},{}) tmpl={} data3={}",
                e.duration, e.data[0], e.data[1], e.data[2], e.data[3]
            );
        }
    }
    let stale = s
        .effects
        .iter()
        .filter(|e| e.used == 0 && e.data[3] >= 20)
        .count();
    println!("free effect slots with data[3] >= 20: {stale}");
    let first: Vec<(usize, u8, u32)> = s
        .effects
        .iter()
        .enumerate()
        .skip(1)
        .filter(|(_, e)| e.used == 0)
        .take(15)
        .map(|(i, e)| (i, e.effect_type, e.data[3]))
        .collect();
    println!("first free slots (idx, last type, data3): {first:?}");
}
