"""Disposable fixture contract for long streamed reasoning (thinking).

The E2E harness and every provider/renderer fixture that must prove full
reasoning preservation import this one module, so streaming, durable storage
and rendered-UI checks describe the same text instead of three approximations.

The contract:
- reasoning text contains one Unicode first/middle/last marker, in order;
- the stream is split into small deltas so markers (and multi-byte characters)
  cross delta boundaries;
- the answer delta is distinct from the reasoning text.
"""
MARKER_FIRST = "⟦thinking:first:α⟧"
MARKER_MIDDLE = "⟦thinking:middle:β⟧"
MARKER_LAST = "⟦thinking:last:γ⟧"
ANSWER = "Fixture thinking answer"

REASONING_LINES = 160
REASONING_CHUNK = 23
ANSWER_CHUNK = 7


def reasoning_lines(count=REASONING_LINES):
    """Deterministic long reasoning: newline-rich, Unicode, bounded."""
    lines = []
    for index in range(count):
        if index == 0:
            body = f"{MARKER_FIRST} opening scan of the fixture transcript"
        elif index == count // 2:
            body = f"midway {MARKER_MIDDLE} the long reasoning continues"
        elif index == count - 1:
            body = f"closing summary {MARKER_LAST}"
        else:
            body = f"reasoning line {index:03d} λμ detail-{index % 7}"
        lines.append(body)
    return lines


def reasoning_text():
    return "\n".join(reasoning_lines())


def split_deltas(text, size):
    assert size > 0
    return [text[offset:offset + size] for offset in range(0, len(text), size)]


def thinking_deltas():
    return split_deltas(reasoning_text(), REASONING_CHUNK)


def answer_deltas():
    return split_deltas(ANSWER, ANSWER_CHUNK)


def markers_split_across_deltas():
    """True when at least one marker spans a delta boundary."""
    text = reasoning_text()
    boundaries = set(range(REASONING_CHUNK, len(text), REASONING_CHUNK))
    for marker in (MARKER_FIRST, MARKER_MIDDLE, MARKER_LAST):
        start = text.index(marker)
        if any(start < boundary < start + len(marker) for boundary in boundaries):
            return True
    return False


def sse_data(payload):
    return ("data: " + payload + "\n\n").encode()


def sse_event(delta, finish_reason=None):
    import json
    chunk = {"choices": [{"index": 0, "delta": delta, "finish_reason": finish_reason}]}
    return sse_data(json.dumps(chunk, ensure_ascii=False))


def reasoning_sse():
    """Complete SSE body for one reasoning turn, flushed per delta by callers."""
    chunks = [sse_event({"reasoning_content": delta}) for delta in thinking_deltas()]
    chunks += [sse_event({"content": delta}) for delta in answer_deltas()]
    chunks += [sse_event({}, "stop"), sse_data("[DONE]")]
    return chunks


def assert_reasoning_exact(observed):
    """Assert one exact, complete copy of the contract reasoning text."""
    assert observed == reasoning_text(), (
        f"reasoning mismatch: expected {len(reasoning_text())} chars, observed {len(observed)}; "
        f"markers first={MARKER_FIRST in observed} middle={MARKER_MIDDLE in observed} last={MARKER_LAST in observed}"
    )
