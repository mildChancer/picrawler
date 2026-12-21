//! The Rust side of the parity harness.
//!
//! [`run_scenarios`] runs scenario JSON (written by `py/scenarios.py`)
//! against the Rust port on a [`SimPlatform`] and returns results in exactly
//! the shape `py/py_oracle.py` produces from the real Python code, so the two
//! can be compared as plain JSON. [`compare`] is the comparison rule both the
//! Python tests and `tests/fixtures.rs` apply (PLAN.md §4).

use picrawler::cell::{self, LegCell, SharedList};
use picrawler::crawler::{Fixes, Options, Picrawler, StepArg, PIN_LIST};
use picrawler::filedb::{self, FileDb};
use picrawler::hat::I2c;
use picrawler::platform::{Event, Platform, SimConfig, SimPlatform};
use picrawler::py::{self, fmt, math, text, Float, Int, Num, PyErr, PyExc, PyResult};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};

/// The umask both oracles run under, so file modes are comparable.
pub const UMASK: u32 = 0o022;

/// Events per op kept verbatim before only head/tail are kept.
const ALL_LIMIT: usize = 120;
const HEAD_TAIL: usize = 50;

// ---------------------------------------------------------------- encoding

/// A Python number as JSON: `{"i": "<decimal>"}` or `{"f": "0x<bits>"}`
/// (`{"f": "nan"}` for any NaN, PLAN.md D4).
pub fn enc_num(x: Num) -> Value {
    match x {
        Int(i) => json!({ "i": i.to_string() }),
        Float(f) if f.is_nan() => json!({ "f": "nan" }),
        Float(f) => json!({ "f": format!("0x{:016x}", f.to_bits()) }),
    }
}

/// Decode a JSON number written by [`enc_num`] (or by the generator).
pub fn dec_num(v: &Value) -> PyResult<Num> {
    if let Some(s) = v.get("i").and_then(Value::as_str) {
        return s
            .parse::<i128>()
            .map(Int)
            .map_err(|_| PyErr::unsupported("int literal outside the 128-bit range (PLAN.md D2)"));
    }
    if let Some(s) = v.get("f").and_then(Value::as_str) {
        if s == "nan" {
            return Ok(Float(f64::NAN));
        }
        let bits = u64::from_str_radix(s.trim_start_matches("0x"), 16)
            .unwrap_or_else(|_| panic!("bad float bits {:?}", s));
        return Ok(Float(f64::from_bits(bits)));
    }
    panic!("not an encoded number: {}", v)
}

fn enc_nums(v: &[Num]) -> Value {
    Value::Array(v.iter().map(|&x| enc_num(x)).collect())
}

fn enc_leg(v: [Num; 3]) -> Value {
    enc_nums(&v)
}

fn enc_frame(f: &[LegCell]) -> Value {
    Value::Array(f.iter().map(|l| enc_leg(l.get())).collect())
}

fn enc_frame_vals(f: &[[Num; 3]]) -> Value {
    Value::Array(f.iter().map(|&l| enc_leg(l)).collect())
}

fn enc_int(v: i128) -> Value {
    match i64::try_from(v) {
        Ok(x) => json!(x),
        Err(_) => json!(format!("big:{}", v)),
    }
}

fn err_value(e: &PyErr, norm: &dyn Fn(&str) -> String) -> Value {
    json!({ "err": [e.exc.name(), norm(&e.msg)] })
}

fn enc_event(e: &Event, norm: &dyn Fn(&str) -> String) -> Value {
    match e {
        Event::Open { bus, h, fail } => json!({"ev": "open", "bus": bus, "h": h, "fail": fail}),
        Event::WriteWord {
            h,
            addr,
            reg,
            value,
            fail,
        } => json!({
            "ev": "w16", "h": h, "addr": addr, "reg": reg, "val": enc_int(*value), "fail": fail
        }),
        Event::Which { cmd, found } => json!({"ev": "which", "cmd": norm(cmd), "found": found}),
        Event::Path { cmd, path } => json!({"ev": "path", "cmd": norm(cmd), "path": norm(path)}),
        Event::Run { cmd } => json!({"ev": "run", "cmd": norm(cmd)}),
        Event::Popen { cmd } => json!({"ev": "popen", "cmd": norm(cmd)}),
        Event::FixOwner {
            path,
            mode,
            owner,
            dirs,
        } => json!({
            "ev": "fix_owner",
            "path": norm(path),
            "mode": mode,
            "owner": owner,
            "dirs": dirs.iter().map(|d| norm(d)).collect::<Vec<_>>(),
        }),
        Event::Sleep { secs } => json!({"ev": "sleep", "v": enc_num(*secs)}),
        Event::Print { text } => json!({"ev": "print", "text": norm(text)}),
    }
}

/// Count, SHA-256 of the canonical JSON lines, and the events themselves
/// (all of them, or the first and last `HEAD_TAIL`).
pub fn summarize(events: &[Value]) -> Value {
    let mut h = Sha256::new();
    for e in events {
        h.update(
            serde_json::to_string(e)
                .expect("event serializes")
                .as_bytes(),
        );
        h.update(b"\n");
    }
    let sha: String = h.finalize().iter().map(|b| format!("{:02x}", b)).collect();
    if events.len() <= ALL_LIMIT {
        json!({"n": events.len(), "sha": sha, "all": events})
    } else {
        json!({
            "n": events.len(),
            "sha": sha,
            "head": &events[..HEAD_TAIL],
            "tail": &events[events.len() - HEAD_TAIL..],
        })
    }
}

// ------------------------------------------------------------- scenarios

enum Var {
    Leg(LegCell),
    Frame(Vec<LegCell>),
    Nums(SharedList),
}

struct Ctx {
    tmp: String,
    sim: SimPlatform,
    robot: Option<Picrawler>,
    db: Option<FileDb>,
    vars: BTreeMap<String, Var>,
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("missing string {:?} in {}", k, v))
}

/// The op's `"safe"` flag: the safe offsets file (absent means original).
fn safe(op: &Value) -> bool {
    b(op, "safe")
}

/// The op's `"env"`: `HOME` (relative to the scenario directory, but kept as
/// written, trailing slashes included) and `SUDO_USER` (absent: unset).
/// Scenarios run one at a time (the fixture tests hold a lock).
fn set_env(op: &Value, tmp: &str) {
    let Some(env) = op.get("env") else { return };
    std::env::set_var("HOME", format!("{}/{}", tmp, s(env, "HOME")));
    match env.get("SUDO_USER").and_then(Value::as_str) {
        Some(u) => std::env::set_var("SUDO_USER", u),
        None => std::env::remove_var("SUDO_USER"),
    }
}

fn i(v: &Value, k: &str) -> i64 {
    v.get(k)
        .and_then(Value::as_i64)
        .unwrap_or_else(|| panic!("missing int {:?} in {}", k, v))
}

fn b(v: &Value, k: &str) -> bool {
    v.get(k).and_then(Value::as_bool).unwrap_or(false)
}

fn arr<'a>(v: &'a Value, what: &str) -> &'a Vec<Value> {
    v.as_array()
        .unwrap_or_else(|| panic!("{} must be a list: {}", what, v))
}

fn num_arg(v: &Value, k: &str) -> PyResult<Num> {
    dec_num(
        v.get(k)
            .unwrap_or_else(|| panic!("missing number {:?} in {}", k, v)),
    )
}

fn opt_num_arg(v: &Value, k: &str) -> PyResult<Option<Num>> {
    match v.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(x) => dec_num(x).map(Some),
    }
}

fn nums_lit(v: &Value) -> PyResult<Vec<Num>> {
    arr(v, "number list").iter().map(dec_num).collect()
}

fn leg_lit(v: &Value) -> PyResult<[Num; 3]> {
    let a = arr(v, "leg");
    assert_eq!(a.len(), 3, "a leg has 3 numbers: {}", v);
    Ok([dec_num(&a[0])?, dec_num(&a[1])?, dec_num(&a[2])?])
}

fn config_from(v: Option<&Value>) -> SimConfig {
    let mut c = SimConfig::default();
    let Some(v) = v else { return c };
    if let Some(x) = v.get("which_found") {
        c.which_found = arr(x, "which_found")
            .iter()
            .map(|s| s.as_str().expect("str").to_string())
            .collect();
    }
    if let Some(x) = v.get("command_paths") {
        c.command_paths = arr(x, "command_paths")
            .iter()
            .map(|p| {
                let p = arr(p, "pair");
                (
                    p[0].as_str().expect("str").to_string(),
                    p[1].as_str().expect("str").to_string(),
                )
            })
            .collect();
    }
    if let Some(x) = v.get("scan_outputs") {
        c.scan_outputs = arr(x, "scan_outputs")
            .iter()
            .map(|s| s.as_str().expect("str").to_string())
            .collect();
    }
    let set = |x: Option<&Value>| -> BTreeSet<u64> {
        x.map(|x| {
            arr(x, "set")
                .iter()
                .map(|n| n.as_u64().expect("index"))
                .collect()
        })
        .unwrap_or_default()
    };
    c.fail_opens = set(v.get("fail_opens"));
    c.fail_writes = set(v.get("fail_writes"));
    if let Some(u) = v.get("user").and_then(Value::as_str) {
        c.user = u.to_string();
    }
    if let Some(t) = v.get("time0") {
        c.time0 = dec_num(t).expect("time0").to_f64();
    }
    c
}

fn hex_decode(h: &str) -> Vec<u8> {
    (0..h.len())
        .step_by(2)
        .map(|k| u8::from_str_radix(&h[k..k + 2], 16).expect("hex"))
        .collect()
}

/// Empty `tmp` and create the scenario's starting files.
fn setup_files(tmp: &str, files: Option<&Value>) {
    let _ = fs::remove_dir_all(tmp);
    fs::create_dir_all(tmp).expect("create tmp");
    fs::set_permissions(tmp, fs::Permissions::from_mode(0o755)).expect("chmod tmp");
    let Some(files) = files else { return };
    for f in arr(files, "files") {
        let path = format!("{}/{}", tmp, s(f, "path"));
        match s(f, "type") {
            "dir" => fs::create_dir_all(&path).expect("mkdir"),
            "file" => {
                let data = match (f.get("text"), f.get("hex")) {
                    (Some(t), _) => t.as_str().expect("text").as_bytes().to_vec(),
                    (_, Some(h)) => hex_decode(h.as_str().expect("hex")),
                    _ => Vec::new(),
                };
                fs::write(&path, data).expect("write file");
            }
            "symlink" => symlink(s(f, "target"), &path).expect("symlink"),
            t => panic!("unknown file type {}", t),
        }
        if let Some(m) = f.get("mode").and_then(Value::as_u64) {
            fs::set_permissions(&path, fs::Permissions::from_mode(m as u32)).expect("chmod");
        }
        if let Some(t) = f.get("mtime").and_then(Value::as_u64) {
            let t = std::time::UNIX_EPOCH + std::time::Duration::from_nanos(t);
            let file = fs::File::options().append(true).open(&path);
            file.and_then(|f| f.set_modified(t)).expect("utime");
        }
    }
}

fn files_snapshot(root: &str) -> Value {
    fn walk(root: &str, rel: &str, out: &mut Vec<Value>) {
        let dir = if rel.is_empty() {
            root.to_string()
        } else {
            format!("{}/{}", root, rel)
        };
        let mut names: Vec<String> = match fs::read_dir(&dir) {
            Ok(rd) => rd
                .map(|e| {
                    e.expect("dir entry")
                        .file_name()
                        .into_string()
                        .expect("utf-8 name")
                })
                .collect(),
            Err(_) => return,
        };
        names.sort();
        for name in names {
            let relp = if rel.is_empty() {
                name.clone()
            } else {
                format!("{}/{}", rel, name)
            };
            let full = format!("{}/{}", root, relp);
            let md = fs::symlink_metadata(&full).expect("lstat");
            let mode = md.permissions().mode() & 0o7777;
            if md.file_type().is_symlink() {
                let target = fs::read_link(&full).expect("readlink");
                out.push(json!({"path": relp, "type": "link",
                                "target": target.to_str().expect("utf-8 target")}));
            } else if md.is_dir() {
                out.push(json!({"path": relp, "type": "dir", "mode": mode}));
                walk(root, &relp, out);
            } else {
                let data = fs::read(&full).expect("read");
                let content = match String::from_utf8(data) {
                    Ok(t) => json!({"text": t}),
                    Err(e) => {
                        json!({"hex": e.into_bytes().iter().map(|b| format!("{:02x}", b)).collect::<String>()})
                    }
                };
                out.push(json!({"path": relp, "type": "file", "mode": mode, "data": content}));
            }
        }
    }
    let mut out = Vec::new();
    walk(root, "", &mut out);
    Value::Array(out)
}

impl Ctx {
    fn norm(&self) -> impl Fn(&str) -> String + '_ {
        move |x: &str| x.replace(&self.tmp, "$TMP")
    }

    fn path(&self, rel: &str) -> String {
        format!("{}/{}", self.tmp, rel)
    }

    fn robot(&mut self) -> PyResult<&mut Picrawler> {
        self.robot
            .as_mut()
            .ok_or_else(|| PyErr::new(PyExc::NameError, "no robot (harness)"))
    }

    /// `self.vars[name]` (KeyError when a bind did not happen).
    fn var(&self, name: &str) -> PyResult<&Var> {
        self.vars
            .get(name)
            .ok_or_else(|| PyErr::new(PyExc::KeyError, format!("'{}'", name)))
    }

    fn leg_expr(&self, v: &Value) -> PyResult<LegCell> {
        if v.is_array() {
            return Ok(LegCell::new(leg_lit(v)?));
        }
        let name = s(v, "var");
        match (self.var(name)?, v.get("idx").and_then(Value::as_i64)) {
            (Var::Leg(l), None) => Ok(l.clone()),
            (Var::Frame(f), Some(k)) => py::list_get(f, k),
            _ => panic!("bad leg reference {}", v),
        }
    }

    fn frame_expr(&self, v: &Value) -> PyResult<Vec<LegCell>> {
        if let Some(a) = v.as_array() {
            return a.iter().map(|l| self.leg_expr(l)).collect();
        }
        match self.var(s(v, "var"))? {
            Var::Frame(f) => Ok(f.clone()),
            _ => panic!("bad frame reference {}", v),
        }
    }

    fn step_item(&self, v: &Value) -> PyResult<StepArg> {
        if let Some(n) = v.get("name") {
            return Ok(StepArg::Name(n.as_str().expect("name").to_string()));
        }
        if let Some(f) = v.get("frame") {
            return Ok(StepArg::Frame(self.frame_expr(f)?));
        }
        assert!(v.get("other").is_some(), "bad step item {}", v);
        Ok(StepArg::Other)
    }

    fn opt_leg(&self, v: &Value, k: &str) -> PyResult<Option<LegCell>> {
        match v.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(x) => self.leg_expr(x).map(Some),
        }
    }

    fn bind(&mut self, op: &Value, var: Var) {
        if let Some(name) = op.get("bind").and_then(Value::as_str) {
            self.vars.insert(name.to_string(), var);
        }
    }

    fn snapshot(&self) -> Value {
        let mut out = Map::new();
        let mut leg_ids: Vec<usize> = Vec::new();
        let mut num_ids: Vec<usize> = Vec::new();
        let mut legs: HashMap<usize, usize> = HashMap::new();
        let mut lists: HashMap<usize, usize> = HashMap::new();
        let mut leg_id = |l: &LegCell, ids: &mut Vec<usize>| {
            let k = legs.len();
            ids.push(*legs.entry(l.id()).or_insert(k));
        };
        let mut list_id = |l: &SharedList, ids: &mut Vec<usize>| {
            let k = lists.len();
            ids.push(*lists.entry(l.id()).or_insert(k));
        };
        if let Some(r) = &self.robot {
            out.insert("current_coord".into(), enc_frame(&r.current_coord));
            out.insert("coord_temp".into(), enc_frame(&r.coord_temp));
            out.insert(
                "stand_position".into(),
                enc_num(Int(r.stand_position as i128)),
            );
            let ml = &r.move_list;
            out.insert(
                "move_list".into(),
                json!({
                    "z_current": enc_num(ml.z_current),
                    "stand_position": enc_num(ml.stand_position),
                    "ready_state": enc_num(ml.ready_state),
                    "angle": enc_num(ml.angle),
                }),
            );
            out.insert(
                "step_list".into(),
                Value::Array(
                    r.step_list
                        .iter()
                        .map(|(k, frames)| {
                            json!([k, frames.iter().map(|f| enc_frame(f)).collect::<Vec<_>>()])
                        })
                        .collect(),
                ),
            );
            out.insert(
                "move_list_add".into(),
                Value::Array(
                    r.move_list_add
                        .iter()
                        .map(|(k, items)| match items {
                            None => json!([k, null]),
                            Some(items) => {
                                json!([k, items.iter().map(enc_step_item).collect::<Vec<_>>()])
                            }
                        })
                        .collect(),
                ),
            );
            let rb = &r.robot;
            out.insert(
                "servo_positions".into(),
                enc_nums(&rb.servo_positions.get()),
            );
            out.insert(
                "calibrate_position".into(),
                enc_nums(&rb.calibrate_position.get()),
            );
            out.insert("offset".into(), enc_nums(&rb.offset));
            out.insert("direction".into(), enc_nums(&rb.direction));
            out.insert("origin_positions".into(), enc_nums(&rb.origin_positions));
            out.insert(
                "servos".into(),
                Value::Array(
                    rb.servo_list
                        .iter()
                        .map(|sv| {
                            json!([
                                sv.pwm.channel,
                                sv.pwm.i2c.address,
                                sv.pwm.timer_index,
                                sv.pwm.i2c.handle
                            ])
                        })
                        .collect(),
                ),
            );
            for l in &r.current_coord {
                leg_id(l, &mut leg_ids);
            }
            for l in &r.coord_temp {
                leg_id(l, &mut leg_ids);
            }
            for (_, frames) in &r.step_list {
                for f in frames {
                    for l in f {
                        leg_id(l, &mut leg_ids);
                    }
                }
            }
            for (_, items) in &r.move_list_add {
                for item in items.iter().flatten() {
                    if let StepArg::Frame(f) = item {
                        for l in f {
                            leg_id(l, &mut leg_ids);
                        }
                    }
                }
            }
            list_id(&rb.servo_positions, &mut num_ids);
            list_id(&rb.calibrate_position, &mut num_ids);
        }
        let d1 = cell::default_do_single_leg();
        let d2 = cell::default_mix_step();
        out.insert(
            "defaults".into(),
            json!({"do_single_leg": enc_leg(d1.get()), "mix_step": enc_leg(d2.get())}),
        );
        leg_id(&d1, &mut leg_ids);
        leg_id(&d2, &mut leg_ids);
        let mut vars = Map::new();
        for (name, v) in &self.vars {
            match v {
                Var::Leg(l) => {
                    vars.insert(name.clone(), enc_leg(l.get()));
                    leg_id(l, &mut leg_ids);
                }
                Var::Frame(f) => {
                    vars.insert(name.clone(), enc_frame(f));
                    for l in f {
                        leg_id(l, &mut leg_ids);
                    }
                }
                Var::Nums(nl) => {
                    vars.insert(name.clone(), enc_nums(&nl.get()));
                    list_id(nl, &mut num_ids);
                }
            }
        }
        out.insert("vars".into(), Value::Object(vars));
        out.insert("leg_ids".into(), json!(leg_ids));
        out.insert("num_ids".into(), json!(num_ids));
        out.insert("clock".into(), enc_num(Float(self.sim.clock())));
        out.insert("files".into(), files_snapshot(&self.tmp));
        Value::Object(out)
    }

    /// Run one op; `Ok(value)` is the op's return value as JSON.
    fn op(&mut self, op: &Value) -> PyResult<Value> {
        match s(op, "op") {
            "new" => {
                let pin_list = match op.get("pin_list") {
                    None | Some(Value::Null) => PIN_LIST.to_vec(),
                    Some(p) => arr(p, "pin_list")
                        .iter()
                        .map(|x| x.as_i64().expect("pin"))
                        .collect(),
                };
                let init_angles = match op.get("init_angles") {
                    None | Some(Value::Null) => None,
                    Some(a) => Some(nums_lit(a)?),
                };
                set_env(op, &self.tmp);
                // null: the default file, in the home that "env" gives
                let offset_file = op["offset_file"].as_str().map(|f| self.path(f));
                assert!(offset_file.is_some() || op.get("env").is_some());
                self.robot = None;
                let r = Picrawler::new(
                    Box::new(self.sim.clone()),
                    Options {
                        pin_list,
                        init_angles,
                        offset_file,
                        fixes: Fixes {
                            safe_offsets_file: safe(op),
                            library_fixes: b(op, "library"),
                        },
                    },
                )?;
                self.robot = Some(r);
                Ok(Value::Null)
            }
            "let" => {
                let name = s(op, "var").to_string();
                let var = if let Some(f) = op.get("frame") {
                    Var::Frame(self.frame_expr(f)?)
                } else if let Some(l) = op.get("leg") {
                    Var::Leg(LegCell::new(leg_lit(l)?))
                } else {
                    Var::Nums(SharedList::new(nums_lit(&op["nums"])?))
                };
                self.vars.insert(name, var);
                Ok(Value::Null)
            }
            "setitem" => {
                let t = &op["target"];
                if let Some(Var::Nums(l)) = t
                    .get("var")
                    .and_then(Value::as_str)
                    .and_then(|v| self.vars.get(v))
                {
                    l.set_item(i(op, "i"), num_arg(op, "value")?)?;
                } else {
                    self.leg_expr(t)?
                        .set_item(i(op, "i"), num_arg(op, "value")?)?;
                }
                Ok(Value::Null)
            }
            "fs" => {
                let path = self.path(s(op, "path"));
                match s(op, "action") {
                    "remove" => fs::remove_file(&path).expect("remove"),
                    "rmtree" => fs::remove_dir_all(&path).expect("rmtree"),
                    "mkdir" => fs::create_dir_all(&path).expect("mkdir"),
                    "write" => fs::write(&path, s(op, "text")).expect("write"),
                    a => panic!("unknown fs action {}", a),
                }
                Ok(Value::Null)
            }
            "set" => {
                let v = i(op, "value");
                assert_eq!(s(op, "attr"), "stand_position");
                self.robot()?.stand_position = v;
                Ok(Value::Null)
            }
            "move_list_set" => {
                let v = num_arg(op, "value")?;
                let ml = &mut self.robot()?.move_list;
                match s(op, "attr") {
                    "z_current" => ml.z_current = v,
                    "stand_position" => ml.stand_position = v,
                    "ready_state" => ml.ready_state = v,
                    "angle" => ml.angle = v,
                    a => panic!("unknown MoveList attribute {}", a),
                }
                Ok(Value::Null)
            }
            "snapshot" => Ok(self.snapshot()),
            "call" => self.call(op),
            "py" => py_op(self, op),
            "migrate" => {
                let (old, new) = (self.path(s(op, "old")), self.path(s(op, "new")));
                let owner = op["owner"].as_str();
                filedb::migrate_offsets(&mut self.sim.clone(), &old, &new, s(op, "key"), owner)?;
                Ok(Value::Null)
            }
            "filedb_new" => {
                let path = self.path(s(op, "path"));
                let mut sim = self.sim.clone();
                let user = sim.user_name()?;
                self.db = None;
                self.db = Some(FileDb::new(
                    &mut sim,
                    &path,
                    Some("774"),
                    Some(&user),
                    safe(op),
                )?);
                Ok(Value::Null)
            }
            "filedb_get" => {
                let Some(db) = self.db.as_ref() else {
                    return Err(PyErr::new(
                        PyExc::AttributeError,
                        "'NoneType' object has no attribute 'get'",
                    ));
                };
                Ok(json!(db.get(s(op, "name"), s(op, "default"))?))
            }
            "filedb_set" => {
                let Some(db) = self.db.as_ref() else {
                    return Err(PyErr::new(
                        PyExc::AttributeError,
                        "'NoneType' object has no attribute 'set'",
                    ));
                };
                db.set(s(op, "name"), s(op, "value"))?;
                Ok(Value::Null)
            }
            o => panic!("unknown op {}", o),
        }
    }

    fn call(&mut self, op: &Value) -> PyResult<Value> {
        let m = s(op, "m");
        match m {
            "do_action" => {
                let speed = num_arg(op, "speed")?;
                let r = self.robot()?;
                r.do_action(s(op, "name"), i(op, "step"), speed)?;
                Ok(Value::Null)
            }
            "do_step" => {
                let item = self.step_item(&op["step"])?;
                let speed = num_arg(op, "speed")?;
                let israise = b(op, "israise");
                Ok(match self.robot()?.do_step(&item, speed, israise)? {
                    Some(angles) => enc_nums(&angles),
                    None => Value::Null,
                })
            }
            "set_angle" => {
                let angles: Vec<[Num; 3]> = arr(&op["angles"], "angles")
                    .iter()
                    .map(leg_lit)
                    .collect::<PyResult<_>>()?;
                let speed = num_arg(op, "speed")?;
                let israise = b(op, "israise");
                let out = self.robot()?.set_angle(&angles, speed, israise)?;
                Ok(enc_nums(&out))
            }
            "coord2polar" => {
                let c = leg_lit(&op["coord"])?;
                Ok(enc_leg(self.robot()?.coord2polar(c)?))
            }
            "polar2coord" => {
                let a = leg_lit(&op["angles"])?;
                Ok(enc_leg(self.robot()?.polar2coord(a)?))
            }
            "limit" => {
                let (lo, hi, x) = (num_arg(op, "min")?, num_arg(op, "max")?, num_arg(op, "x")?);
                Ok(enc_num(self.robot()?.limit(lo, hi, x)))
            }
            "limit_angle" => {
                let a = leg_lit(&op["angles"])?;
                let (flag, out) = self.robot()?.limit_angle(a);
                Ok(json!([flag, enc_leg(out)]))
            }
            "current_step_leg_value" => {
                let v = self.robot()?.current_step_leg_value(i(op, "leg"))?;
                self.bind(op, Var::Leg(LegCell::new(v)));
                Ok(enc_leg(v))
            }
            "current_step_all_leg_value" => {
                let f = self.robot()?.current_step_all_leg_value();
                let out = enc_frame(&f);
                self.bind(op, Var::Frame(f));
                Ok(out)
            }
            "current_step_all_leg_angle" => {
                let v = self.robot()?.current_step_all_leg_angle();
                self.bind(op, Var::Nums(SharedList::new(v.clone())));
                Ok(enc_nums(&v))
            }
            "do_single_leg" => {
                let coord = self.opt_leg(op, "coord")?;
                let speed = opt_num_arg(op, "speed")?.unwrap_or(Int(50));
                self.robot()?.do_single_leg(i(op, "leg"), coord, speed)?;
                Ok(Value::Null)
            }
            "mix_step" => {
                let basic = self.frame_expr(&op["basic"])?;
                let coord = self.opt_leg(op, "coord")?;
                let f = self.robot()?.mix_step(&basic, i(op, "leg"), coord)?;
                let out = enc_frame(&f);
                self.bind(op, Var::Frame(f));
                Ok(out)
            }
            "add_action" => {
                let items = match op.get("actions") {
                    None | Some(Value::Null) => None,
                    Some(a) => Some(
                        arr(a, "actions")
                            .iter()
                            .map(|x| self.step_item(x))
                            .collect::<PyResult<Vec<_>>>()?,
                    ),
                };
                self.robot()?.add_action(s(op, "name"), items);
                Ok(Value::Null)
            }
            "cali_helper_web" => {
                let r = self.robot()?;
                r.cali_helper_web(i(op, "leg"), s(op, "pos"), i(op, "enter"))?;
                Ok(Value::Null)
            }
            "servo_move" => {
                let targets = nums_lit(&op["targets"])?;
                let speed = num_arg(op, "speed")?;
                let bpm = opt_num_arg(op, "bpm")?;
                self.robot()?.servo_move(&targets, speed, bpm)?;
                Ok(Value::Null)
            }
            "servo_write_all" => {
                let a = nums_lit(&op["angles"])?;
                self.robot()?.servo_write_all(&a)?;
                Ok(Value::Null)
            }
            "servo_write_raw" => {
                let a = nums_lit(&op["angles"])?;
                self.robot()?.servo_write_raw(&a)?;
                Ok(Value::Null)
            }
            "set_offset" => {
                let a = nums_lit(&op["offsets"])?;
                self.robot()?.set_offset(&a)?;
                Ok(Value::Null)
            }
            "calibration" => {
                self.robot()?.calibration()?;
                Ok(Value::Null)
            }
            "soft_reset" => {
                self.robot()?.soft_reset()?;
                Ok(Value::Null)
            }
            "reset" => {
                self.robot()?;
                let list = match op.get("list") {
                    None | Some(Value::Null) => None,
                    Some(v) if v.is_array() => Some(SharedList::new(nums_lit(v)?)),
                    Some(v) => match self.var(s(v, "var"))? {
                        Var::Nums(l) => Some(l.clone()),
                        _ => panic!("bad nums reference {}", v),
                    },
                };
                self.robot()?.reset(list)?;
                Ok(Value::Null)
            }
            "ml_state" => {
                let ml = &self.robot()?.move_list;
                Ok(json!({
                    "z_current": enc_num(ml.z_current),
                    "stand_position": enc_num(ml.stand_position),
                    "ready_state": enc_num(ml.ready_state),
                    "angle": enc_num(ml.angle),
                }))
            }
            "move_list_get" => {
                let frames = self.robot()?.move_list.get(s(op, "name"))?;
                Ok(Value::Array(
                    frames.iter().map(|f| enc_frame_vals(f)).collect(),
                ))
            }
            "move_list_call" => {
                let ml = &mut self.robot()?.move_list;
                let args: Vec<Num> = match op.get("args") {
                    Some(a) => nums_lit(a)?,
                    None => Vec::new(),
                };
                match s(op, "fn") {
                    "turn_angle_coord" => Ok(enc_nums(&ml.turn_angle_coord(args[0])?)),
                    "rotate_body_absolute_x" => {
                        Ok(enc_frame_vals(&ml.rotate_body_absolute_x(args[0])?))
                    }
                    "rotate_body_absolute_y" => {
                        Ok(enc_frame_vals(&ml.rotate_body_absolute_y(args[0])?))
                    }
                    "move_body_absolute" => Ok(enc_frame_vals(
                        &ml.move_body_absolute(args[0], args[1], args[2])?,
                    )),
                    "to_rad" => Ok(enc_num(ml.to_rad(args[0])?)),
                    "is_sit" => Ok(json!(ml.is_sit())),
                    "is_stand" => Ok(json!(ml.is_stand())),
                    f => panic!("unknown MoveList function {}", f),
                }
            }
            _ => panic!("unknown method {}", m),
        }
    }
}

fn enc_step_item(item: &StepArg) -> Value {
    match item {
        StepArg::Name(n) => json!({ "name": n }),
        StepArg::Frame(f) => json!({ "frame": enc_frame(f) }),
        StepArg::Other => json!({ "other": true }),
    }
}

/// Section 1 differential cases: one CPython operation on encoded values.
fn py_op(ctx: &mut Ctx, op: &Value) -> PyResult<Value> {
    let args: &Vec<Value> = match op.get("args") {
        Some(a) => arr(a, "args"),
        None => panic!("py op without args"),
    };
    let a = |k: usize| dec_num(&args[k]);
    let st = |k: usize| args[k].as_str().expect("string arg").to_string();
    let f = s(op, "fn");
    let r: Value = match f {
        "add" => enc_num((a(0)? + a(1)?).get()?),
        "sub" => enc_num((a(0)? - a(1)?).get()?),
        "mul" => enc_num((a(0)? * a(1)?).get()?),
        "truediv" => enc_num((a(0)? / a(1)?).get()?),
        "pow" => enc_num(a(0)?.pow(a(1)?)?),
        "neg" => enc_num((-a(0)?).get()?),
        "abs" => enc_num(a(0)?.abs()?),
        "cmp" => {
            let (x, y) = (a(0)?, a(1)?);
            json!([
                x.py_eq(y),
                x.py_ne(y),
                x.py_lt(y),
                x.py_le(y),
                x.py_gt(y),
                x.py_ge(y)
            ])
        }
        "min2" => enc_num(py::py_min2(a(0)?, a(1)?)),
        "max2" => enc_num(py::py_max2(a(0)?, a(1)?)),
        "minl" => enc_num(py::py_min(&nums_lit(&args[0])?)?),
        "maxl" => enc_num(py::py_max(&nums_lit(&args[0])?)?),
        "int" => enc_num(Int(a(0)?.to_int()?)),
        "float" => enc_num(Float(a(0)?.to_f64())),
        "round0" => enc_num(Int(a(0)?.round0()?)),
        "round_nd" => {
            let nd = a(1)?;
            let Int(nd) = nd else {
                panic!("ndigits must be an int")
            };
            let nd = i64::try_from(nd).map_err(|_| PyErr::unsupported("ndigits beyond i64"))?;
            enc_num(a(0)?.round_nd(nd)?)
        }
        "repr" => json!(fmt::num_repr(a(0)?)),
        "list_repr" => json!(fmt::list_repr(&nums_lit(&args[0])?)),
        "truthy" => json!(a(0)?.truthy()),
        "sqrt" => enc_num(math::sqrt(a(0)?).get()?),
        "acos" => enc_num(math::acos(a(0)?).get()?),
        "sin" => enc_num(math::sin(a(0)?).get()?),
        "cos" => enc_num(math::cos(a(0)?).get()?),
        "atan" => enc_num(math::atan(a(0)?).get()?),
        "atan2" => enc_num(math::atan2(a(0)?, a(1)?).get()?),
        "mpow" => enc_num(math::mpow(a(0)?, a(1)?).get()?),
        "float_str" => enc_num(Float(text::float_from_str(&st(0))?)),
        "int_hex" => match text::int_from_str_base16(&st(0))? {
            Some(v) => enc_num(Int(v as i128)),
            None => Value::Null,
        },
        "strip" => json!(text::strip(&st(0))),
        "readlines" => json!(text::readlines_universal(&st(0))),
        "scan" => {
            let i2c = I2c {
                bus: 1,
                handle: 0,
                address: 0,
            };
            let mut sim = ctx.sim.clone();
            json!(i2c.scan(&mut sim)?)
        }
        _ => panic!("unknown py function {}", f),
    };
    Ok(r)
}

/// Run one scenario in a fresh state; `tmp` is the scenario's private
/// directory (emptied first).
pub fn run_scenario(sc: &Value, tmp: &str) -> Value {
    cell::reset_mutable_defaults();
    setup_files(tmp, sc.get("config").and_then(|c| c.get("files")));
    let sim = SimPlatform::new(config_from(sc.get("config")));
    let mut ctx = Ctx {
        tmp: tmp.to_string(),
        sim,
        robot: None,
        db: None,
        vars: BTreeMap::new(),
    };
    let mut results = Vec::new();
    for op in arr(&sc["ops"], "ops") {
        let r = ctx.op(op);
        let events: Vec<Value> = {
            let norm = ctx.norm();
            ctx.sim
                .take_events()
                .iter()
                .map(|e| enc_event(e, &norm))
                .collect()
        };
        let r = match r {
            Ok(v) => json!({ "ok": v }),
            Err(e) => err_value(&e, &ctx.norm()),
        };
        results.push(json!({"r": r, "ev": summarize(&events)}));
    }
    drop(ctx);
    cell::reset_mutable_defaults();
    json!({"name": sc["name"], "results": results})
}

/// Run a list of scenarios.
pub fn run_scenarios(scenarios: &[Value], tmp: &str) -> Vec<Value> {
    // SAFETY: umask only changes this process's file-creation mask.
    unsafe {
        libc::umask(UMASK as libc::mode_t);
    }
    scenarios.iter().map(|sc| run_scenario(sc, tmp)).collect()
}

/// The comparison rule (PLAN.md §4): op results must be identical, except
/// that an op the generator flagged `"unsupported": true` may return
/// `Unsupported` in Rust, which ends the comparison of that scenario.
/// Returns a description of the first difference.
pub fn compare(scenario: &Value, py: &Value, rs: &Value) -> Result<(), String> {
    let ops = arr(&scenario["ops"], "ops");
    let pr = arr(&py["results"], "python results");
    let rr = arr(&rs["results"], "rust results");
    if pr.len() != ops.len() || rr.len() != ops.len() {
        return Err(format!(
            "scenario {}: {} ops, but {} Python and {} Rust results",
            scenario["name"],
            ops.len(),
            pr.len(),
            rr.len()
        ));
    }
    for (k, op) in ops.iter().enumerate() {
        let (p, r) = (&pr[k], &rr[k]);
        if p == r {
            continue;
        }
        let rust_unsupported = r["r"]["err"][0] == "Unsupported";
        if rust_unsupported && b(op, "unsupported") {
            return Ok(());
        }
        return Err(format!(
            "scenario {} op #{} {}\n  python: {}\n  rust:   {}",
            scenario["name"],
            k,
            op,
            serde_json::to_string(p).unwrap_or_default(),
            serde_json::to_string(r).unwrap_or_default()
        ));
    }
    Ok(())
}
