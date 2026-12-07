"""Bounded cleanup for subprocesses started by the fixtures."""
import subprocess
import sys


def stop_child(process):
    process.terminate()
    try:
        process.wait(timeout=10)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait(timeout=5)


def report_cleanup_errors(errors):
    if not errors:
        return
    failure = sys.exception()
    if failure is None:
        raise ExceptionGroup("Fixture cleanup failed", errors)
    for error in errors:
        failure.add_note(f"Fixture cleanup failed: {error!r}")
