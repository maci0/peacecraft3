//! Run a local synthetic .rpl, assert outcomes and compare canonical traces.
#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::process::ExitCode {
    match execute() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err((code, message)) => {
            eprintln!("playrun: {message}");
            std::process::ExitCode::from(code)
        }
    }
}
#[cfg(target_arch = "wasm32")]
fn main() {}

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
fn read_bounded_text(path: &str) -> Result<String, String> {
    String::from_utf8(read_bounded(path)?).map_err(|e| e.to_string())
}

#[cfg(not(target_arch = "wasm32"))]
fn write_atomically(output: &str, bytes: &[u8]) -> std::io::Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT_STAGE: AtomicU64 = AtomicU64::new(0);
    let stage = NEXT_STAGE.fetch_add(1, Ordering::Relaxed);
    let destination = std::path::Path::new(output);
    let name = destination
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let staging_name = format!(".playrun-{}-{stage}-{name}.tmp", std::process::id());
    let staging = match destination.parent().filter(|p| !p.as_os_str().is_empty()) {
        Some(dir) => dir.join(&staging_name),
        None => std::path::PathBuf::from(&staging_name),
    };
    let staged = || -> std::io::Result<()> {
        std::fs::write(&staging, bytes)?;
        std::fs::rename(&staging, destination)
    };
    let result = staged();
    if result.is_err() {
        let _ = std::fs::remove_file(&staging);
    }
    result
}

#[cfg(not(target_arch = "wasm32"))]
fn execute() -> Result<(), (u8, String)> {
    use pcx_play::{Rpl, Trace, first_divergence};
    let usage = "usage: playrun <scenario.rpl> <output.trace> [--runs <count>] [--baseline <baseline.trace>] [--max-work <count>]";
    let mut args = std::env::args().skip(1);
    let first = args.next();
    if first
        .as_deref()
        .is_some_and(|a| matches!(a, "-h" | "--help" | "help"))
    {
        println!("{usage}");
        return Ok(());
    }
    let path = first.ok_or((2, usage.into()))?;
    let output = args.next().ok_or((2, usage.into()))?;
    let mut runs = 1usize;
    let mut baseline = None;
    let mut max_work = None;
    while let Some(option) = args.next() {
        let value = args.next().ok_or((2, usage.into()))?;
        match option.as_str() {
            "--runs" => {
                runs = value
                    .parse()
                    .map_err(|_| (2, format!("invalid run count {value:?}")))?
            }
            "--baseline" => {
                if baseline.replace(value).is_some() {
                    return Err((2, "duplicate baseline".into()));
                }
            }
            "--max-work" => {
                max_work = Some(
                    value
                        .parse::<u64>()
                        .map_err(|_| (2, "invalid max work".into()))?,
                )
            }
            _ => return Err((2, format!("unknown option {option:?}; {usage}"))),
        }
    }
    if runs == 0 {
        return Err((2, "run count must be positive".into()));
    }
    let same_file = |left: &str, right: &str| {
        left == right
            || match (std::fs::canonicalize(left), std::fs::canonicalize(right)) {
                (Ok(left), Ok(right)) => left == right,
                _ => false,
            }
    };
    if same_file(&path, &output)
        || baseline
            .as_deref()
            .is_some_and(|baseline| same_file(baseline, &output))
    {
        return Err((2, "output must differ from scenario and baseline".into()));
    }
    let source = read_bounded_text(&path).map_err(|e| (2, format!("{path}: {e}")))?;
    let rpl = Rpl::parse(&source).map_err(|e| (2, format!("{path}:{e}")))?;
    // A conservative, reproducible harness work estimate; never a timing gate.
    // The model is the generator's, so this gate and the generator's own
    // ceiling cannot drift apart.
    let work = pcx_play::generator::work_estimate(
        rpl.scenario.ticks,
        rpl.scenario.spawns.len(),
        rpl.scenario.script.len(),
    )
    .checked_mul(u128::from(runs as u64))
    .and_then(|work| u64::try_from(work).ok())
    .ok_or((2, "work estimate overflow".into()))?;
    if max_work.is_some_and(|max| work > max) {
        return Err((
            1,
            format!("work {work} exceeds limit {}", max_work.unwrap()),
        ));
    }
    let expected = if let Some(path) = &baseline {
        let bytes = read_bounded(path).map_err(|e| (2, format!("{path}: {e}")))?;
        Some(Trace::decode(&bytes).map_err(|e| (2, format!("{path}: {e}")))?)
    } else {
        None
    };
    let first = rpl.run().map_err(|e| (1, format!("{path}: {e}")))?;
    let bytes = first.encode();
    for index in 1..runs {
        let next = rpl
            .run()
            .map_err(|e| (1, format!("{path} run {}: {e}", index + 1)))?;
        if bytes != next.encode() {
            return Err((
                1,
                format!(
                    "run {}: {}",
                    index + 1,
                    first_divergence(&first, &next)
                        .map(|d| d.to_string())
                        .unwrap_or_else(|| "canonical bytes diverged".into())
                ),
            ));
        }
    }
    // Retain the candidate trace even on baseline mismatch for diagnosis.
    // Stage beside the destination, then rename over it: a bare `fs::write`
    // truncates the previous trace up front, so a rerun killed mid-write
    // leaves a partial file where a complete one stood.
    write_atomically(&output, &bytes).map_err(|e| (2, format!("{output}: {e}")))?;
    if let Some(expected) = expected
        && let Some(divergence) = first_divergence(&expected, &first)
    {
        return Err((1, divergence.to_string()));
    }
    eprintln!(
        "passed scenario={} runs={runs} ticks={} work={work} hash={:016x}",
        first.header.scenario,
        first.header.tick_count,
        first.canonical_hash()
    );
    Ok(())
}
