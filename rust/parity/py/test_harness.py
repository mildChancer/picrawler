"""Tests of the parity harness itself (run.py): a difference between the
Python and Rust results must never be reported as a match.

    python3 -m pytest rust/parity/py/test_harness.py -q
"""

import copy
import os

import pytest

import run


def sc(name, *ops):
    return {'name': name, 'ops': list(ops)}


def res(name, *rs):
    return {'name': name, 'results': [{'r': r, 'ev': {'n': 0, 'sha': 'e3b0'}} for r in rs]}


OP = {'kind': 'py', 'fn': 'cmp', 'args': []}
FLAGGED = dict(OP, unsupported=True)


def test_identical_results_match():
    s = sc('a', OP)
    assert run.compare(s, res('a', {'ok': [True, False]}), res('a', {'ok': [True, False]})) is None


@pytest.mark.parametrize('py_value, rust_value', [
    (True, 1),          # bool vs int: equal under Python ==
    (False, 0),
    ([True, False], [1, 0]),
    (1, 1.0),           # raw int vs float: equal under Python ==
    ({'k': 0}, {'k': False}),
])
def test_type_differences_are_reported(py_value, rust_value):
    s = sc('a', OP)
    msg = run.compare(s, res('a', {'ok': py_value}), res('a', {'ok': rust_value}))
    assert msg is not None


def test_unsupported_only_where_flagged():
    unsup = {'err': ['Unsupported', 'x']}
    assert run.compare(sc('a', FLAGGED), res('a', {'ok': 1}), res('a', unsup)) is None
    assert run.compare(sc('a', OP), res('a', {'ok': 1}), res('a', unsup)) is not None


def shapes(n=3):
    scs = [sc('s%d' % k, OP, OP) for k in range(n)]
    py = [res('s%d' % k, {'ok': None}, {'ok': None}) for k in range(n)]
    return scs, py, copy.deepcopy(py)


def test_shapes_ok():
    run.check_shapes('suite', *shapes())


def test_missing_scenario_is_an_error():
    # zip() would silently compare only the first two scenarios.
    scs, py, rs = shapes()
    with pytest.raises(RuntimeError, match='scenarios'):
        run.check_shapes('suite', scs, py, rs[:-1])
    with pytest.raises(RuntimeError, match='scenarios'):
        run.check_shapes('suite', scs, py[:-1], rs)


def test_empty_results_are_an_error():
    scs, py, rs = shapes()
    with pytest.raises(RuntimeError, match='scenarios'):
        run.check_shapes('suite', scs, [], [])


def test_scenario_order_is_checked():
    scs, py, rs = shapes()
    rs[0], rs[1] = rs[1], rs[0]
    with pytest.raises(RuntimeError, match='s1'):
        run.check_shapes('suite', scs, py, rs)


def test_result_count_per_scenario_is_checked():
    scs, py, rs = shapes()
    rs[1]['results'].pop()
    with pytest.raises(RuntimeError, match='s1'):
        run.check_shapes('suite', scs, py, rs)
    scs, py, rs = shapes()
    py[2]['results'].append(py[2]['results'][0])
    with pytest.raises(RuntimeError, match='s2'):
        run.check_shapes('suite', scs, py, rs)


def test_keep_refuses_a_directory_it_did_not_make(tmp_path):
    # --keep used to delete whatever directory it was given.
    precious = tmp_path / 'home'
    precious.mkdir()
    (precious / 'notes.txt').write_text('keep me')
    with pytest.raises(SystemExit):
        run.prepare_keep_dir(str(precious))
    assert (precious / 'notes.txt').read_text() == 'keep me'


def test_keep_reuses_its_own_directory(tmp_path):
    d = str(tmp_path / 'out')
    run.prepare_keep_dir(d)            # new: created and marked
    open(os.path.join(d, 'old.json'), 'w').close()
    run.prepare_keep_dir(d)            # its own: emptied
    assert sorted(os.listdir(d)) == [run.KEEP_MARKER]
    run.prepare_keep_dir(str(tmp_path / 'empty'))   # missing is fine too
    os.makedirs(str(tmp_path / 'blank'))
    run.prepare_keep_dir(str(tmp_path / 'blank'))   # empty is fine


def test_run_suite_rejects_missing_results(monkeypatch, tmp_path):
    # The whole path: a Rust run that answers only some scenarios must fail,
    # not report the suite as matching.
    def lossy(name, scs, work):
        py = [res(s['name'], *[{'ok': None}] * len(s['ops'])) for s in scs]
        return py, copy.deepcopy(py)[:-1]
    monkeypatch.setattr(run, 'run_oracles', lossy)
    with pytest.raises(RuntimeError, match='scenarios'):
        run.run_suite('hat', 1, str(tmp_path), False)


def test_run_suite_counts_type_differences_as_failures(monkeypatch, tmp_path):
    def bool_vs_int(name, scs, work):
        py = [res(s['name'], *[{'ok': True}] * len(s['ops'])) for s in scs]
        rs = [res(s['name'], *[{'ok': 1}] * len(s['ops'])) for s in scs]
        return py, rs
    monkeypatch.setattr(run, 'run_oracles', bool_vs_int)
    _, n, _, _, failures = run.run_suite('hat', 1, str(tmp_path), False)
    assert len(failures) == n
