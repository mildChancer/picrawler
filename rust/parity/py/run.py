#!/usr/bin/env python3
"""Run the parity suites against the real Python code and the Rust port.

For each suite: generate the scenarios (scenarios.py), run py_oracle.py and
the Rust `rust_oracle` on them (in parallel, each in its own temporary
directory), and compare the results with the rule of PLAN.md section 4 (the
same rule as `compare` in ../src/lib.rs).

    python3 rust/parity/py/run.py                  # every suite
    python3 rust/parity/py/run.py names fuzz       # some suites
    python3 rust/parity/py/run.py --scale 5 fuzz   # bigger random suites
    python3 rust/parity/py/run.py --write-fixtures # record ../fixtures/*.json

Exit status 0 means every scenario matched.
"""

import argparse
import concurrent.futures
import hashlib
import importlib.metadata
import json
import os
import platform
import shutil
import subprocess
import sys
import tempfile

import scenarios

HERE = os.path.dirname(os.path.abspath(__file__))
RUST = os.path.dirname(os.path.dirname(HERE))
FIXTURES = os.path.join(RUST, 'parity', 'fixtures')
ORACLE = os.path.join(RUST, 'target', 'release', 'rust_oracle')
# Results up to this size are kept verbatim in fixtures, larger ones as hashes.
FIXTURE_INLINE = 512
# Marks a --keep directory as made by this script (so it may be emptied).
KEEP_MARKER = '.parity-keep'


def canon(obj):
    return json.dumps(obj, sort_keys=True, separators=(',', ':'), ensure_ascii=False)


def sha16(obj):
    return hashlib.sha256(canon(obj).encode('utf-8')).hexdigest()[:16]


def build_rust():
    subprocess.run(['cargo', 'build', '--quiet', '--release', '-p', 'picrawler-parity'],
                   cwd=RUST, check=True)


def oracle_env():
    env = dict(os.environ)
    env['PYTHONUTF8'] = '1'
    env['PYTHONDONTWRITEBYTECODE'] = '1'
    return env


def run_oracles(name, scs, work):
    """Run both oracles on one suite; returns (python results, rust results)."""
    d = os.path.join(work, name)
    os.makedirs(d)
    inp = os.path.join(d, 'scenarios.json')
    with open(inp, 'w', encoding='utf-8') as f:
        json.dump(scs, f, ensure_ascii=False)
    py_out, rs_out = os.path.join(d, 'py.json'), os.path.join(d, 'rs.json')
    procs = [
        subprocess.Popen([sys.executable, os.path.join(HERE, 'py_oracle.py'),
                          '--tmp', os.path.join(d, 'py_tmp'), '--in', inp, '--out', py_out],
                         env=oracle_env()),
        subprocess.Popen([ORACLE, '--tmp', os.path.join(d, 'rs_tmp'), '--in', inp,
                          '--out', rs_out], env=oracle_env()),
    ]
    codes = [p.wait() for p in procs]
    if codes != [0, 0]:
        raise RuntimeError('%s: oracle exit codes (python, rust) = %s' % (name, codes))
    with open(py_out, encoding='utf-8') as f:
        py = json.load(f)
    with open(rs_out, encoding='utf-8') as f:
        rs = json.load(f)
    return py, rs


def check_shapes(name, scs, py, rs):
    """Both oracles must answer every scenario, in order, with one result per
    op; otherwise zip() and the comparison would skip what is missing."""
    if not (len(scs) == len(py) == len(rs)):
        raise RuntimeError('%s: %d scenarios, but %d Python and %d Rust results'
                           % (name, len(scs), len(py), len(rs)))
    for sc, p, r in zip(scs, py, rs):
        if not (p.get('name') == sc['name'] == r.get('name')):
            raise RuntimeError('%s: scenario %s answered as %r (Python) / %r (Rust)'
                               % (name, sc['name'], p.get('name'), r.get('name')))
        n = len(sc['ops'])
        if not (len(p['results']) == n == len(r['results'])):
            raise RuntimeError('%s: scenario %s has %d ops, but %d Python and %d Rust results'
                               % (name, sc['name'], n, len(p['results']), len(r['results'])))


def compare(sc, py, rs):
    """The PLAN.md section 4 rule. Returns None or a description.

    Results are compared as canonical JSON text, not with ==, which would
    let True match 1 and 1 match 1.0."""
    for k, op in enumerate(sc['ops']):
        p, r = py['results'][k], rs['results'][k]
        if canon(p) == canon(r):
            continue
        err = r['r'].get('err')
        if err and err[0] == 'Unsupported' and op.get('unsupported'):
            return None
        return 'scenario %s op #%d %s\n  python: %s\n  rust:   %s' % (
            sc['name'], k, canon(op)[:300], canon(p)[:1500], canon(r)[:1500])
    return None


def compact(results):
    """Fixture form of one scenario's Python results: per op the result (or
    its hash when large) and, when there were events, their count + hash."""
    out = []
    for res in results['results']:
        e = {}
        if res['ev']['n']:
            e['ev'] = '%d:%s' % (res['ev']['n'], res['ev']['sha'][:16])
        if len(canon(res['r'])) <= FIXTURE_INLINE:
            e['r'] = res['r']
        else:
            e['rh'] = sha16(res['r'])
        out.append(e)
    return out


def write_fixture(name, scs, py, scale):
    os.makedirs(FIXTURES, exist_ok=True)
    doc = {
        'suite': name,
        'scale': scale,
        'recorded_with': {
            'python': platform.python_version(),
            'robot_hat': importlib.metadata.version('robot_hat'),
            'machine': platform.machine(),
        },
        'scenarios': scs,
        'expected': [compact(r) for r in py],
    }
    with open(os.path.join(FIXTURES, name + '.json'), 'w', encoding='utf-8') as f:
        f.write(canon(doc))
        f.write('\n')


def run_suite(name, scale, work, write):
    scs = scenarios.build(name, scale)
    py, rs = run_oracles(name, scs, work)
    check_shapes(name, scs, py, rs)
    failures = []
    stopped = 0
    for sc, p, r in zip(scs, py, rs):
        msg = compare(sc, p, r)
        if msg:
            failures.append(msg)
        elif canon(p) != canon(r):
            stopped += 1
    if write and not failures:
        write_fixture(name, scs, py, scale)
    ops = sum(len(sc['ops']) for sc in scs)
    return name, len(scs), ops, stopped, failures


def prepare_keep_dir(path):
    """Make `path` an empty directory for --keep. Only a directory this
    script made (it holds KEEP_MARKER) or an empty one is emptied; anything
    else is refused rather than deleted."""
    if os.path.lexists(path):
        if not os.path.isdir(path) or os.path.islink(path):
            sys.exit('--keep %s: not a directory' % path)
        entries = os.listdir(path)
        if entries and KEEP_MARKER not in entries:
            sys.exit('--keep %s: directory is not empty and was not made by run.py; '
                     'choose a new one' % path)
        for e in entries:
            full = os.path.join(path, e)
            if os.path.isdir(full) and not os.path.islink(full):
                shutil.rmtree(full)
            else:
                os.remove(full)
    else:
        os.makedirs(path)
    open(os.path.join(path, KEEP_MARKER), 'w').close()


def main():
    ap = argparse.ArgumentParser(description=__doc__.split('\n')[0])
    ap.add_argument('suites', nargs='*', help='default: all of %s' % scenarios.ALL_SUITES)
    ap.add_argument('--scale', type=int, default=1)
    ap.add_argument('--write-fixtures', action='store_true')
    ap.add_argument('--no-build', action='store_true')
    ap.add_argument('--keep', help='keep the oracle files in this directory '
                    '(a new or empty one, or one made by an earlier --keep)')
    ap.add_argument('--show', type=int, default=5, help='failures shown per suite')
    a = ap.parse_args()
    suites = a.suites or scenarios.ALL_SUITES
    for s in suites:
        if s not in scenarios.SUITES:
            ap.error('unknown suite %r' % s)
    if a.write_fixtures and a.scale != 1:
        ap.error('fixtures are recorded at --scale 1')
    if not a.no_build:
        build_rust()
    if a.keep:
        prepare_keep_dir(a.keep)
        work = a.keep
    else:
        work = tempfile.mkdtemp(prefix='parity-')
    bad = 0
    try:
        with concurrent.futures.ThreadPoolExecutor(max_workers=max(1, os.cpu_count() // 2)) as ex:
            futs = [ex.submit(run_suite, s, a.scale, work, a.write_fixtures) for s in suites]
            for fut in futs:
                name, n_sc, n_ops, stopped, failures = fut.result()
                status = 'ok' if not failures else 'FAIL (%d scenarios)' % len(failures)
                print('%-11s %4d scenarios %6d ops  %3d stopped at Unsupported  %s'
                      % (name, n_sc, n_ops, stopped, status))
                for msg in failures[:a.show]:
                    print('  ' + msg.replace('\n', '\n  '))
                bad += len(failures)
    finally:
        if not a.keep:
            shutil.rmtree(work, ignore_errors=True)
    print('all suites match' if not bad else '%d scenarios differ' % bad)
    return 0 if not bad else 1


if __name__ == '__main__':
    sys.exit(main())
