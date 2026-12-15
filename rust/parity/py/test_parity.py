"""Layer B of the parity tests (rust/PLAN.md section 5): every suite run live
against the real picrawler + robot_hat code and the Rust port, which must
give identical results.

    python3 -m pytest rust/parity/py -q
"""

import os
import shutil
import tempfile

import pytest

import run
import scenarios


@pytest.fixture(scope='session')
def work():
    run.build_rust()
    d = tempfile.mkdtemp(prefix='parity-')
    yield d
    shutil.rmtree(d, ignore_errors=True)


@pytest.mark.parametrize('suite', scenarios.ALL_SUITES)
def test_suite(suite, work):
    name, n_scenarios, n_ops, stopped, failures = run.run_suite(
        suite, int(os.environ.get('PARITY_SCALE', '1')), work, write=False)
    assert n_scenarios > 0
    assert not failures, '\n'.join(failures[:5])
