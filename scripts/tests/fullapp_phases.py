"""Explicit aggregation for the full-app acceptance phases.

The full-app job requests both the broad CLI/daemon phase (``all``) and the
focused reasoning phase (``thinking``). The aggregate may only report
acceptance when every requested phase actually executed and passed. Component
passes stay visible separately, and a failing broad phase is never dropped or
relabeled by the focused phase.
"""

REQUESTED_PHASES = ('all', 'thinking')


def summarize_fullapp_phases(exits, requested=REQUESTED_PHASES):
    """Aggregate requested phase exit codes without hiding any requested phase.

    ``exits`` maps a phase name to its process exit code (or ``None`` when the
    phase did not run). The result keeps the raw exits plus explicit executed,
    failed and not-executed lists; ``passed`` is true only when every requested
    phase ran and exited zero.
    """
    requested = list(requested)
    executed = []
    failed = []
    not_executed = []
    for name in requested:
        value = exits.get(name)
        if value is None:
            not_executed.append(name)
            continue
        executed.append(name)
        if value != 0:
            failed.append(name)
    if not_executed:
        summary = 'requested phases did not run: ' + ', '.join(not_executed)
    elif failed:
        summary = 'failed phases: ' + ', '.join(failed)
    else:
        summary = 'all requested phases passed'
    return {
        'passed': not not_executed and not failed,
        'requested': requested,
        'executed': executed,
        'failed': failed,
        'not_executed': not_executed,
        'exits': {name: exits.get(name) for name in requested},
        'summary': summary,
    }
