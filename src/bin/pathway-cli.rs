//! Command line interface for pathway models (no GUI): `pathway-cli <command> <file> [--option value …]`.

#[path = "../headless.rs"]
mod headless;

use serde_json::{Map, Value};

fn usage() {
    eprintln!("pathway-cli {} — analyse and convert pathway models\n", env!("CARGO_PKG_VERSION"));
    eprintln!("Usage: pathway-cli <command> <file> [--option value …]   (JSON on stdout; --text for compact output)\n");
    eprintln!("Commands:");
    for t in headless::TOOLS {
        eprintln!("  {:<11} {}", t.name, t.desc);
        for p in t.params.iter().filter(|p| p.name != "file") {
            eprintln!("      --{:<14} {}{}", p.name.replace('_', "-"), p.desc, if p.required { " (required)" } else { "" });
        }
    }
    eprintln!("\nExamples:\n  pathway-cli info e_coli_core.json.gz\n  pathway-cli fba model.xml --top 10\n  pathway-cli convert model.xml out.json.gz\n  pathway-cli efm net.meta --substrate GLC --product ETOH\n  pathway-cli mcp-config      (print the settings for the MCP server)");
}

fn parse(args: &[String]) -> Result<Value, String> {
    let mut m = Map::new();
    let mut positional = vec![];
    let mut i = 0;
    while i < args.len() {
        if let Some(k) = args[i].strip_prefix("--") {
            let k = k.replace('-', "_");
            if k == "text" {
                m.insert(k, Value::Bool(true));
                i += 1;
                continue;
            }
            // a flag without value (next argument missing or another option) means `true`
            let v = match args.get(i + 1) {
                Some(v) if !v.starts_with("--") => v.clone(),
                _ => {
                    m.insert(k, Value::Bool(true));
                    i += 1;
                    continue;
                }
            };
            // values stay strings (ids can look like numbers); the tools convert them
            let jv = Value::String(v);
            m.insert(k, jv);
            i += 2;
        } else {
            positional.push(args[i].clone());
            i += 1;
        }
    }
    // positional arguments: file first, then the required parameters in order
    let mut it = positional.into_iter();
    m.entry("file").or_insert_with(|| it.next().map(Value::String).unwrap_or(Value::Null));
    Ok(Value::Object(m).also(it.collect()))
}

trait Also {
    fn also(self, rest: Vec<String>) -> Self;
}
impl Also for Value {
    fn also(self, rest: Vec<String>) -> Self {
        // extra positionals are kept for the command to claim (see `main`)
        let mut v = self;
        if let Value::Object(m) = &mut v {
            m.insert("_rest".into(), Value::Array(rest.into_iter().map(Value::String).collect()));
        }
        v
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = match args.first().map(String::as_str) {
        None | Some("-h") | Some("--help") | Some("help") => return usage(),
        Some("-V") | Some("--version") => return println!("pathway-cli {}", env!("CARGO_PKG_VERSION")),
        Some("mcp-config") => {
            let exe = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join(if cfg!(windows) { "pathway-mcp.exe" } else { "pathway-mcp" })));
            let cfg = serde_json::json!({"mcpServers": {"pathway": {"command": exe.map(|p| p.display().to_string()).unwrap_or_else(|| "pathway-mcp".into()), "args": []}}});
            return println!("{}", serde_json::to_string_pretty(&cfg).unwrap());
        }
        Some(c) => c.to_string(),
    };
    let Some(tool) = headless::TOOLS.iter().find(|t| t.name == cmd.replace('-', "_")) else {
        eprintln!("unknown command `{cmd}`\n");
        usage();
        std::process::exit(2);
    };
    let mut a = match parse(&args[1..]) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    // remaining positionals fill the other required parameters in order (e.g. `convert in out`, `path in A B`)
    let rest: Vec<String> = a.get("_rest").and_then(|v| v.as_array()).map(|v| v.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
    if let Value::Object(m) = &mut a {
        m.remove("_rest");
        let mut it = rest.into_iter();
        for p in tool.params.iter().filter(|p| p.required && p.name != "file") {
            if !m.contains_key(p.name) {
                if let Some(v) = it.next() {
                    m.insert(p.name.into(), Value::String(v));
                }
            }
        }
    }
    let compact = a.get("text").is_some();
    match headless::call(tool.name, &a) {
        Ok(v) => println!("{}", if compact { serde_json::to_string(&v) } else { serde_json::to_string_pretty(&v) }.unwrap()),
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    }
}
