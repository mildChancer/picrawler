//! Layer C of the parity tests (PLAN.md section 5): replay the scenarios
//! recorded in `fixtures/*.json` against the Rust port and compare with the
//! outputs recorded from the real Python code. Needs no Python.
//!
//! A fixture keeps, for every op, the Python result (or a hash of it when it
//! is large) and the count and hash of the hardware/stdout events. The rule
//! is the one of `compare`: identical, except that an op flagged
//! `"unsupported"` may end the scenario with `Unsupported`.
//!
//! Regenerate with `python3 rust/parity/py/run.py --write-fixtures`.

use picrawler_parity::run_scenarios;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;
use std::sync::Mutex;

/// The mutable default arguments are process-wide (PLAN.md D11), like in
/// Python, so suites must not run at the same time in one process.
static SERIAL: Mutex<()> = Mutex::new(());

fn sha16(v: &Value) -> String {
    let canon = serde_json::to_string(v).expect("serializes");
    let digest = Sha256::digest(canon.as_bytes());
    digest
        .iter()
        .take(8)
        .map(|b| format!("{:02x}", b))
        .collect()
}

/// Compare one op's Rust result with the recorded Python entry.
fn same(expected: &Value, got: &Value) -> bool {
    let r_ok = match (expected.get("r"), expected.get("rh")) {
        (Some(r), _) => r == &got["r"],
        (None, Some(h)) => h.as_str() == Some(sha16(&got["r"]).as_str()),
        _ => panic!("fixture entry without a result: {}", expected),
    };
    let n = got["ev"]["n"].as_u64().expect("event count");
    let ev = if n == 0 {
        String::new()
    } else {
        format!("{}:{}", n, &got["ev"]["sha"].as_str().expect("sha")[..16])
    };
    r_ok && expected.get("ev").and_then(Value::as_str).unwrap_or("") == ev
}

fn check_suite(name: &str) {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures");
    let path = dir.join(format!("{}.json", name));
    let doc: Value = serde_json::from_str(&fs::read_to_string(&path).expect("read fixture"))
        .expect("fixture is JSON");
    let scenarios = doc["scenarios"].as_array().expect("scenarios");
    let expected = doc["expected"].as_array().expect("expected");
    assert_eq!(scenarios.len(), expected.len());
    let tmp = format!("{}/fixture-{}", env!("CARGO_TARGET_TMPDIR"), name);
    let results = run_scenarios(scenarios, &tmp);
    let _ = fs::remove_dir_all(&tmp);
    // zip() below would silently skip anything missing on either side.
    assert!(!scenarios.is_empty(), "{}: fixture has no scenarios", name);
    assert_eq!(
        results.len(),
        scenarios.len(),
        "{}: Rust results per scenario",
        name
    );
    let mut failures = Vec::new();
    for ((sc, exp), got) in scenarios.iter().zip(expected).zip(&results) {
        assert_eq!(got["name"], sc["name"], "{}: scenario order", name);
        let ops = sc["ops"].as_array().expect("ops");
        let exp = exp.as_array().expect("expected ops");
        let got = got["results"].as_array().expect("results");
        assert_eq!(
            exp.len(),
            ops.len(),
            "{} {}: recorded results per op",
            name,
            sc["name"]
        );
        assert_eq!(
            got.len(),
            ops.len(),
            "{} {}: Rust results per op",
            name,
            sc["name"]
        );
        for (k, op) in ops.iter().enumerate() {
            if same(&exp[k], &got[k]) {
                continue;
            }
            let unsupported = got[k]["r"]["err"][0] == "Unsupported";
            if unsupported && op.get("unsupported").and_then(Value::as_bool) == Some(true) {
                break;
            }
            failures.push(format!(
                "{} op #{} {}\n  python (recorded): {}\n  rust: r={} ev.n={}",
                sc["name"], k, op, exp[k], got[k]["r"], got[k]["ev"]["n"]
            ));
            break;
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} scenarios differ from the recorded Python output:\n{}",
        failures.len(),
        scenarios.len(),
        failures
            .iter()
            .take(5)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

macro_rules! suites {
    ($($name:ident),*) => {
        $(
            #[test]
            fn $name() {
                check_suite(stringify!($name));
            }
        )*
    };
}

suites!(pymath, kinematics, gaits, names, controller, robot, hat, filedb, safefile, library, fuzz);
