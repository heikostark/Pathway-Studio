//! Tools shared by the command line (`pathway-cli`) and the MCP server (`pathway-mcp`).
//! No GUI code: everything runs on `pathwaykit`. Results are JSON text.

#![allow(dead_code)]

use pathwaykit as pk;
use pk::{Format, Pathway};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::path::Path;

pub struct Param {
    pub name: &'static str,
    /// JSON schema type: string, number, integer, boolean
    pub ty: &'static str,
    pub desc: &'static str,
    pub required: bool,
}

pub struct Tool {
    pub name: &'static str,
    pub desc: &'static str,
    pub params: &'static [Param],
}

const FILE: Param = Param { name: "file", ty: "string", desc: "Path of the model file (SBML, KGML, BioPAX, GPML, COBRA JSON, Metatool, MAT, optionally .gz)", required: true };
const CAP: Param = Param { name: "bound_cap", ty: "number", desc: "Clamp flux bounds to ±this value (helps the solver with huge bounds)", required: false };

pub const TOOLS: &[Tool] = &[
    Tool { name: "info", desc: "Format, size and metadata of a model: counts of entities / reactions / compartments, objective, boundary species", params: &[FILE] },
    Tool {
        name: "convert",
        desc: "Convert a model to another format. The format comes from `format` or from the extension of `output` (sbml, kgml, biopax, gpml, json, metatool, graphml, gml; add .gz for compression)",
        params: &[
            FILE,
            Param { name: "output", ty: "string", desc: "Output file", required: true },
            Param { name: "format", ty: "string", desc: "sbml | kgml | biopax | gpml | json | metatool | graphml | gml", required: false },
        ],
    },
    Tool {
        name: "fba",
        desc: "Flux balance analysis with the objective stored in the model. Returns the objective value and all non-zero fluxes",
        params: &[FILE, CAP, Param { name: "top", ty: "integer", desc: "Only the N largest fluxes (default: all)", required: false }],
    },
    Tool {
        name: "fva",
        desc: "Flux variability analysis: minimum and maximum flux of every reaction at a fraction of the optimal objective",
        params: &[FILE, CAP, Param { name: "fraction", ty: "number", desc: "Fraction of the optimum (default 1.0)", required: false }],
    },
    Tool {
        name: "knockouts",
        desc: "Single knock-out scan: objective value after removing each reaction (or gene); null = infeasible",
        params: &[
            FILE,
            CAP,
            Param { name: "kind", ty: "string", desc: "reaction (default) or gene", required: false },
            Param { name: "essential_only", ty: "boolean", desc: "Only list knock-outs that drop growth below 1 % of the wild type", required: false },
        ],
    },
    Tool {
        name: "efm",
        desc: "Elementary flux modes (small and medium networks; the number of modes can explode). Optional filter by consumed substrate / formed product with the yield (product per substrate)",
        params: &[
            FILE,
            Param { name: "max_modes", ty: "integer", desc: "Stop at this many modes (default 100000)", required: false },
            Param { name: "max_seconds", ty: "number", desc: "Time limit in seconds (default 60)", required: false },
            Param { name: "substrate", ty: "string", desc: "Boundary species that must be consumed", required: false },
            Param { name: "product", ty: "string", desc: "Boundary species that must be formed", required: false },
            Param { name: "limit", ty: "integer", desc: "How many modes to list (default 20; sorted by yield if substrate and product are given)", required: false },
        ],
    },
    Tool {
        name: "path",
        desc: "Shortest path between two species through the reaction network",
        params: &[
            FILE,
            Param { name: "from", ty: "string", desc: "Entity id", required: true },
            Param { name: "to", ty: "string", desc: "Entity id", required: true },
            Param { name: "ignore", ty: "string", desc: "Comma separated entity ids that may not be used (currency metabolites)", required: false },
        ],
    },
    Tool { name: "dead_ends", desc: "Dead-end metabolites (only produced or only consumed)", params: &[FILE] },
    Tool { name: "components", desc: "Connected components of the network", params: &[FILE] },
    Tool {
        name: "cycles",
        desc: "Cycles in the species graph",
        params: &[FILE, Param { name: "ignore", ty: "string", desc: "Comma separated entity ids to leave out", required: false }],
    },
    Tool {
        name: "scope",
        desc: "Network expansion: reactions and species reachable from the given seed species",
        params: &[FILE, Param { name: "seeds", ty: "string", desc: "Comma separated entity ids", required: true }],
    },
    Tool {
        name: "hubs",
        desc: "Entities that take part in many reactions (ATP, NADH, H2O, …)",
        params: &[FILE, Param { name: "threshold", ty: "integer", desc: "Minimum number of reactions (default 8)", required: false }],
    },
];

// ---------------------------------------------------------------- argument helpers

/// String argument; numbers are accepted too (entity ids such as KGML's `12` are numeric).
fn s(a: &Value, k: &str) -> Option<String> {
    match a.get(k)? {
        Value::String(t) if !t.is_empty() => Some(t.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn req(a: &Value, k: &str) -> Result<String, String> {
    s(a, k).ok_or_else(|| format!("missing argument `{k}`"))
}

fn num(a: &Value, k: &str) -> Option<f64> {
    a.get(k).and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|t| t.parse().ok())))
}

fn flag(a: &Value, k: &str) -> bool {
    a.get(k).is_some_and(|v| v.as_bool().unwrap_or_else(|| v.as_str().is_some_and(|t| t == "true" || t == "1")))
}

fn list(a: &Value, k: &str) -> Vec<String> {
    match a.get(k) {
        Some(Value::Array(v)) => v.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
        Some(Value::Number(n)) => vec![n.to_string()],
        Some(Value::String(t)) => t.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect(),
        _ => vec![],
    }
}

pub fn load(path: &str) -> Result<Pathway, String> {
    let path = Path::new(path);
    match pk::read_file(path) {
        Ok(p) => Ok(p),
        Err(e) => {
            let txt = std::fs::read(path).ok().and_then(|b| pk::gunzip_text(&b));
            txt.and_then(|t| Pathway::from_json(&t).ok()).ok_or_else(|| format!("{}: {e}", path.display()))
        }
    }
}

fn fba_opts(a: &Value) -> pk::fba::FbaOptions {
    pk::fba::FbaOptions { bound_cap: num(a, "bound_cap"), ..Default::default() }
}

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

fn format_of(name: &str) -> Option<Format> {
    Some(match name.to_lowercase().as_str() {
        "sbml" | "xml" => Format::Sbml,
        "kgml" => Format::Kgml,
        "biopax" | "owl" | "rdf" => Format::BioPax,
        "gpml" => Format::Gpml,
        "json" | "cobra" => Format::CobraJson,
        "metatool" | "meta" | "dat" | "txt" => Format::Metatool,
        "graphml" => Format::GraphMl,
        "gml" => Format::Gml,
        _ => return None,
    })
}

fn round(x: f64) -> f64 {
    (x * 1e9).round() / 1e9
}

// ---------------------------------------------------------------- tools

pub fn call(tool: &str, a: &Value) -> Result<Value, String> {
    match tool {
        "info" => {
            let p = load(&req(a, "file")?)?;
            let objective: Vec<_> = p.reactions.iter().filter(|r| r.objective != 0.0).map(|r| json!({"reaction": r.id, "coefficient": r.objective})).collect();
            let boundary: Vec<_> = p.entities.iter().filter(|e| e.boundary).map(|e| e.id.clone()).collect();
            Ok(json!({
                "id": p.id, "name": p.name, "title": p.title, "organism": p.organism,
                "source_format": format!("{:?}", p.source),
                "entities": p.entities.len(), "reactions": p.reactions.len(), "relations": p.relations.len(),
                "compartments": p.compartments.iter().map(|c| json!({"id": c.id, "name": c.name})).collect::<Vec<_>>(),
                "objective": objective, "boundary_species": boundary,
                "genes": p.entities.iter().filter(|e| e.kind == pk::EntityKind::Gene).count(),
            }))
        }
        "convert" => {
            let p = load(&req(a, "file")?)?;
            let out = req(a, "output")?;
            let out = out.as_str();
            let (stem, gz) = match out.strip_suffix(".gz") {
                Some(x) => (x, true),
                None => (out, false),
            };
            let fmt = match s(a, "format") {
                Some(f) => format_of(&f).ok_or_else(|| format!("unknown format `{f}`"))?,
                None => Path::new(stem).extension().and_then(|e| e.to_str()).and_then(format_of).ok_or("cannot tell the format from the extension: pass `format`")?,
            };
            let text = pk::write_string(&p, fmt).map_err(err)?;
            let bytes = if gz { pk::gzip_bytes(text.as_bytes()).map_err(err)? } else { text.into_bytes() };
            std::fs::write(out, &bytes).map_err(err)?;
            Ok(json!({"written": out, "format": format!("{fmt:?}"), "bytes": bytes.len()}))
        }
        "fba" => {
            let p = load(&req(a, "file")?)?;
            let r = pk::fba::fba(&p, &fba_opts(a)).map_err(err)?;
            let mut f: Vec<(&String, f64)> = r.fluxes.iter().filter(|(_, v)| **v != 0.0).map(|(k, v)| (k, *v)).collect();
            let total = f.len();
            f.sort_by(|x, y| y.1.abs().partial_cmp(&x.1.abs()).unwrap_or(std::cmp::Ordering::Equal));
            if let Some(n) = num(a, "top") {
                f.truncate(n as usize);
            }
            let fluxes: Map<String, Value> = f.into_iter().map(|(k, v)| (k.clone(), json!(round(v)))).collect();
            Ok(json!({"objective": round(r.objective), "nonzero_fluxes": total, "fluxes": fluxes}))
        }
        "fva" => {
            let p = load(&req(a, "file")?)?;
            let r = pk::fba::fva(&p, &fba_opts(a), num(a, "fraction").unwrap_or(1.0)).map_err(err)?;
            let m: Map<String, Value> = r.into_iter().map(|(k, (lo, hi))| (k, json!({"min": round(lo), "max": round(hi)}))).collect();
            Ok(Value::Object(m))
        }
        "knockouts" => {
            let p = load(&req(a, "file")?)?;
            let o = fba_opts(a);
            let wt = pk::fba::fba(&p, &o).map_err(err)?.objective;
            let r: BTreeMap<String, Option<f64>> = if s(a, "kind").as_deref() == Some("gene") { pk::fba::single_gene_knockouts(&p, &o) } else { pk::fba::single_reaction_knockouts(&p, &o) }.map_err(err)?;
            let only = flag(a, "essential_only");
            let m: Map<String, Value> = r.into_iter().filter(|(_, v)| !only || v.is_none_or(|x| x.abs() < 0.01 * wt.abs())).map(|(k, v)| (k, json!(v.map(round)))).collect();
            Ok(json!({"wild_type": round(wt), "knockouts": m}))
        }
        "efm" => {
            let p = load(&req(a, "file")?)?;
            let mut o = pk::efm::EfmOptions::default();
            if let Some(n) = num(a, "max_modes") {
                o.max_modes = n as usize;
            }
            if let Some(t) = num(a, "max_seconds") {
                o.max_seconds = t;
            }
            let r = pk::efm::compute(&p, &o)?;
            let net = |i: usize, m: &str| r.overall[i].iter().find(|(x, _)| x == m).map(|(_, c)| *c).unwrap_or(0.0);
            let (sub, prod) = (s(a, "substrate"), s(a, "product"));
            let (sub, prod) = (sub.as_deref(), prod.as_deref());
            let mut idx: Vec<usize> = (0..r.modes.len()).filter(|&i| sub.is_none_or(|m| net(i, m) < 0.0) && prod.is_none_or(|m| net(i, m) > 0.0)).collect();
            let yield_of = |i: usize| match (sub, prod) {
                (Some(sb), Some(pr)) => Some(net(i, pr) / -net(i, sb)),
                _ => None,
            };
            if sub.is_some() && prod.is_some() {
                idx.sort_by(|x, y| yield_of(*y).partial_cmp(&yield_of(*x)).unwrap_or(std::cmp::Ordering::Equal));
            }
            let matching = idx.len();
            idx.truncate(num(a, "limit").map_or(20, |n| n as usize));
            let modes: Vec<Value> = idx
                .into_iter()
                .map(|i| {
                    let fl: Map<String, Value> = r.reactions.iter().zip(&r.modes[i]).filter(|(_, v)| **v != 0.0).map(|(k, v)| (k.clone(), json!(round(*v)))).collect();
                    let ov: Map<String, Value> = r.overall[i].iter().map(|(k, v)| (k.clone(), json!(round(*v)))).collect();
                    json!({"mode": i + 1, "yield": yield_of(i).map(round), "overall": ov, "fluxes": fl})
                })
                .collect();
            Ok(json!({"total_modes": r.modes.len(), "matching": matching, "seconds": round(r.seconds), "modes": modes}))
        }
        "path" => {
            let p = load(&req(a, "file")?)?;
            let ign = list(a, "ignore");
            let ign: Vec<&str> = ign.iter().map(String::as_str).collect();
            match pk::graph::shortest_path(&p, &req(a, "from")?, &req(a, "to")?, &ign) {
                Some(v) => Ok(json!({"found": true, "steps": v.into_iter().map(|(e, r)| json!({"species": e, "via_reaction": r})).collect::<Vec<_>>()})),
                None => Ok(json!({"found": false})),
            }
        }
        "dead_ends" => {
            let p = load(&req(a, "file")?)?;
            let (only_produced, only_consumed) = pk::graph::dead_ends(&p);
            Ok(json!({"only_produced": only_produced, "only_consumed": only_consumed}))
        }
        "components" => {
            let p = load(&req(a, "file")?)?;
            let c = pk::graph::connected_components(&p);
            Ok(json!({"count": c.len(), "components": c}))
        }
        "cycles" => {
            let p = load(&req(a, "file")?)?;
            let ign = list(a, "ignore");
            let ign: Vec<&str> = ign.iter().map(String::as_str).collect();
            let c = pk::graph::cycles(&p, &ign);
            Ok(json!({"count": c.len(), "cycles": c}))
        }
        "scope" => {
            let p = load(&req(a, "file")?)?;
            let seeds = list(a, "seeds");
            let seeds: Vec<&str> = seeds.iter().map(String::as_str).collect();
            let (species, reactions) = pk::graph::scope(&p, &seeds);
            Ok(json!({"species": species, "reactions": reactions}))
        }
        "hubs" => {
            let p = load(&req(a, "file")?)?;
            let n = num(a, "threshold").map_or(8, |n| n as usize);
            let mut count: BTreeMap<&str, usize> = BTreeMap::new();
            for r in &p.reactions {
                let mut seen = std::collections::BTreeSet::new();
                for x in r.reactants.iter().chain(&r.products) {
                    if seen.insert(x.entity.as_str()) {
                        *count.entry(x.entity.as_str()).or_default() += 1;
                    }
                }
            }
            let mut v: Vec<_> = count.into_iter().filter(|(_, c)| *c >= n).collect();
            v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
            Ok(json!(v.into_iter().map(|(k, c)| json!({"entity": k, "reactions": c})).collect::<Vec<_>>()))
        }
        _ => Err(format!("unknown tool `{tool}`")),
    }
}

/// JSON schema of a tool's arguments (for MCP `tools/list`).
pub fn schema(t: &Tool) -> Value {
    let props: Map<String, Value> = t.params.iter().map(|p| (p.name.to_string(), json!({"type": p.ty, "description": p.desc}))).collect();
    let required: Vec<&str> = t.params.iter().filter(|p| p.required).map(|p| p.name).collect();
    json!({"type": "object", "properties": props, "required": required})
}
