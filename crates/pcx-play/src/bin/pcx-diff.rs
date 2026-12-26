//! Compare canonical traces or minimize fresh paired synthetic `.rpl` runs.
//!
//! Prints `unchanged` and exits 0 when the traces agree, one
//! `diverge tick=... field=... left=... right=...` line and exits 1 when they
//! do not, and a usage or parse message on stderr with exit 2 otherwise.

fn main() {
    #[cfg(not(target_arch = "wasm32"))]
    {
        run();
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn run() {
    let args: Vec<String> = std::env::args().collect();
    if args
        .get(1)
        .is_some_and(|arg| matches!(arg.as_str(), "-h" | "--help" | "help"))
    {
        println!(
            "usage: pcx-diff <left.trace> <right.trace> | pcx-diff side-by-side <left.trace> <right.trace> [--format text|json] [--max-ticks <N>] [--only-diffs] | pcx-diff minimize <left.rpl> <right.rpl> <original-seed> <max-oracles> <max-inspections> [candidate-seed ...]"
        );
        return;
    }
    if args.get(1).is_some_and(|arg| arg == "side-by-side") {
        let code = run_side_by_side(&args[2..]);
        std::process::exit(code);
    }
    if args.get(1).is_some_and(|arg| arg == "minimize") {
        match minimize(&args[2..]) {
            Ok(summary) => println!("{summary}"),
            Err(error) => {
                eprintln!("pcx-diff: {error}");
                std::process::exit(2);
            }
        }
        return;
    }
    if args.len() != 3 {
        eprintln!("usage: pcx-diff <left.trace> <right.trace>");
        std::process::exit(2);
    }
    let left = load(&args[1]);
    let right = load(&args[2]);
    let divergence = match (&left, &right) {
        (Loaded::Units(left), Loaded::Units(right)) => {
            pcx_play::first_divergence(left, right).map(|d| d.to_string())
        }
        (Loaded::Script(left), Loaded::Script(right)) => {
            pcx_play::script_trace::first_script_divergence(left, right).map(|d| d.to_string())
        }
        _ => {
            eprintln!("pcx-diff: cannot compare unit-state and script-execution trace schemas");
            std::process::exit(2);
        }
    };
    match divergence {
        None => println!("unchanged"),
        Some(divergence) => {
            println!("{divergence}");
            std::process::exit(1);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy, PartialEq, Eq)]
enum OutputFormat {
    Text,
    Json,
}

#[cfg(not(target_arch = "wasm32"))]
fn parse_side_by_side_args(
    args: &[String],
) -> Result<(String, String, OutputFormat, pcx_play::SideBySideOptions), String> {
    const USAGE: &str = "usage: pcx-diff side-by-side <left.trace> <right.trace> [--format text|json] [--max-ticks <N>] [--only-diffs]";
    let mut format = OutputFormat::Text;
    let mut options = pcx_play::SideBySideOptions::default();
    let mut positionals: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--only-diffs" {
            options.only_diffs = true;
            i += 1;
        } else if arg == "--format" {
            let value = args
                .get(i + 1)
                .ok_or_else(|| format!("missing value for --format\n{USAGE}"))?;
            format = parse_format(value)?;
            i += 2;
        } else if let Some(value) = arg.strip_prefix("--format=") {
            format = parse_format(value)?;
            i += 1;
        } else if arg == "--max-ticks" {
            let value = args
                .get(i + 1)
                .ok_or_else(|| format!("missing value for --max-ticks\n{USAGE}"))?;
            options.max_ticks = parse_max_ticks(value)?;
            i += 2;
        } else if let Some(value) = arg.strip_prefix("--max-ticks=") {
            options.max_ticks = parse_max_ticks(value)?;
            i += 1;
        } else if arg.starts_with('-') {
            return Err(format!("unknown option {arg:?}\n{USAGE}"));
        } else {
            positionals.push(arg.to_string());
            i += 1;
        }
    }
    if positionals.len() != 2 {
        return Err(USAGE.to_string());
    }
    let right = positionals.pop().expect("len == 2");
    let left = positionals.pop().expect("len == 2");
    Ok((left, right, format, options))
}

#[cfg(not(target_arch = "wasm32"))]
fn parse_format(value: &str) -> Result<OutputFormat, String> {
    match value {
        "text" => Ok(OutputFormat::Text),
        "json" => Ok(OutputFormat::Json),
        _ => Err(format!(
            "unsupported --format {value:?} (expected text or json)"
        )),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn parse_max_ticks(value: &str) -> Result<usize, String> {
    let parsed = value
        .parse::<usize>()
        .map_err(|_| format!("invalid --max-ticks {value:?}"))?;
    if parsed == 0 || parsed > pcx_play::HARD_MAX_TICKS {
        return Err(format!(
            "--max-ticks must be between 1 and {} (got {parsed})",
            pcx_play::HARD_MAX_TICKS
        ));
    }
    Ok(parsed)
}

#[cfg(not(target_arch = "wasm32"))]
fn run_side_by_side(args: &[String]) -> i32 {
    let (left_path, right_path, format, options) = match parse_side_by_side_args(args) {
        Ok(parsed) => parsed,
        Err(error) => {
            eprintln!("pcx-diff: {error}");
            return 2;
        }
    };
    let left = load(&left_path);
    let right = load(&right_path);
    let report = match (&left, &right) {
        (Loaded::Units(left), Loaded::Units(right)) => pcx_play::side_by_side(left, right, options),
        (Loaded::Script(left), Loaded::Script(right)) => {
            pcx_play::script_trace::side_by_side_script(left, right, options)
        }
        _ => {
            eprintln!("pcx-diff: cannot compare unit-state and script-execution trace schemas");
            return 2;
        }
    };
    match format {
        OutputFormat::Text => print!("{}", report.to_text()),
        OutputFormat::Json => {
            let rendered = serde_json::to_string_pretty(&report.to_json())
                .expect("side-by-side report serializes");
            println!("{rendered}");
        }
    }
    if report.identical { 0 } else { 1 }
}

/// Bound on one input file; traces and scenarios are far below it.
#[cfg(not(target_arch = "wasm32"))]
const MAX_INPUT_BYTES: u64 = 64 << 20;

#[cfg(not(target_arch = "wasm32"))]
fn read_bounded(path: &str) -> Result<Vec<u8>, String> {
    use std::io::Read as _;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take(MAX_INPUT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_INPUT_BYTES {
        return Err(format!("input exceeds the {MAX_INPUT_BYTES} byte limit"));
    }
    Ok(bytes)
}

#[cfg(not(target_arch = "wasm32"))]
enum Loaded {
    Units(pcx_play::Trace),
    Script(pcx_play::campaign::ChapterTrace),
}

#[cfg(not(target_arch = "wasm32"))]
fn load(path: &str) -> Loaded {
    let bytes = match read_bounded(path) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("pcx-diff: cannot read {path}: {error}");
            std::process::exit(2);
        }
    };
    let decoded = if bytes.starts_with(b"pcx-script-trace ") {
        pcx_play::campaign::ChapterTrace::decode(&bytes).map(Loaded::Script)
    } else {
        pcx_play::Trace::decode(&bytes)
            .map(Loaded::Units)
            .map_err(|e| e.to_string())
    };
    match decoded {
        Ok(trace) => trace,
        Err(error) => {
            eprintln!("pcx-diff: {path} is not a canonical trace: {error}");
            std::process::exit(2);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn minimize(args: &[String]) -> Result<String, String> {
    use pcx_play::minimize::{MinimizationConfig, minimize_differential_seed};
    if args.len() < 5 {
        return Err("usage: pcx-diff minimize <left.rpl> <right.rpl> <original-seed> <max-oracles> <max-inspections> [candidate-seed ...]".into());
    }
    let read = |path: &str| {
        let source = String::from_utf8(read_bounded(path)?).map_err(|e| format!("{path}: {e}"))?;
        pcx_play::Rpl::parse(&source).map_err(|e| format!("{path}: {e}"))
    };
    let mut left = read(&args[0])?;
    let mut right = read(&args[1])?;
    let original = args[2]
        .parse::<u64>()
        .map_err(|_| "invalid original seed")?;
    let max_oracles = args[3]
        .parse::<usize>()
        .map_err(|_| "invalid oracle budget")?;
    let max_inspections = args[4]
        .parse::<usize>()
        .map_err(|_| "invalid inspection budget")?;
    let candidates = args[5..]
        .iter()
        .map(|arg| {
            arg.parse::<u64>()
                .map_err(|_| format!("invalid candidate seed {arg:?}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let config = MinimizationConfig::new(original, candidates, max_oracles)
        .with_max_inspections(max_inspections);
    let result = minimize_differential_seed(config, |seed| {
        left.config.seed = seed;
        right.config.seed = seed;
        let a = left
            .run()
            .map_err(|e| std::io::Error::other(format!("{}: {e}", args[0])))?;
        let b = right
            .run()
            .map_err(|e| std::io::Error::other(format!("{}: {e}", args[1])))?;
        Ok::<_, std::io::Error>((a, b))
    })
    .map_err(|e| e.to_string())?;
    Ok(format!(
        "minimum-seed={} original-seed={} oracle-evaluations={} inspections={} status={:?}\n{}",
        result.minimum_seed,
        result.original_seed,
        result.oracle_evaluations,
        result.inspections,
        result.status,
        result.minimum_divergence,
    ))
}
