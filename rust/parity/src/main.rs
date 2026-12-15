//! `rust_oracle --tmp DIR --in SCENARIOS.json --out RESULTS.json`
//!
//! Runs parity scenarios against the Rust port (see `lib.rs`). The input is
//! a JSON list of scenarios, or an object with a `"scenarios"` list.

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let get = |flag: &str| -> Option<String> {
        args.iter()
            .position(|a| a == flag)
            .and_then(|k| args.get(k + 1).cloned())
    };
    let (Some(tmp), Some(input), Some(output)) = (get("--tmp"), get("--in"), get("--out")) else {
        eprintln!("usage: rust_oracle --tmp DIR --in SCENARIOS.json --out RESULTS.json");
        return ExitCode::from(2);
    };
    let text = match std::fs::read_to_string(&input) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("cannot read {}: {}", input, e);
            return ExitCode::from(2);
        }
    };
    let doc: serde_json::Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("bad scenario JSON: {}", e);
            return ExitCode::from(2);
        }
    };
    let scenarios = match doc.get("scenarios") {
        Some(s) => s.clone(),
        None => doc,
    };
    let Some(list) = scenarios.as_array() else {
        eprintln!("scenarios must be a list");
        return ExitCode::from(2);
    };
    let results = picrawler_parity::run_scenarios(list, &tmp);
    let out = serde_json::to_string(&results).expect("results serialize");
    if let Err(e) = std::fs::write(&output, out) {
        eprintln!("cannot write {}: {}", output, e);
        return ExitCode::from(2);
    }
    ExitCode::SUCCESS
}
