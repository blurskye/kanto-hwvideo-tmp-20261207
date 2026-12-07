#!/usr/bin/env python3
"""Check recorded browser-panel scrolls frame by frame.

Usage: python3 scripts/scroll-sequence.py ROOT...
Finds every *scroll-frames directory under each ROOT. Each holds numbered PNGs of the
page area and meta.json: {"x", "top", "height", "frames": [{"file", "t"}],
"wheels": [{"sent", "t", "dy"}], "source", "page", "predicts"}; times are seconds on one
clock: a wheel was sent at "sent" and the app had it by "t"; dy is +1 for a wheel turned
down. Frames are judged in time order. The pages are scripts/fixtures/scroll-stripes.html:
"page" is its mode (long, sticky, bottom, lock, cancel), and "predicts" says the wheel
turns are mouse-wheel notches the app may move the picture for before the browser does.

A frame fails when it is dimmer than the page before the first wheel, shows no
stripes (a flash or blank), shows stripes that match nothing nearby (another
picture), has moved against the wheel, has a blank band at its top or bottom edge,
or moved the sticky header. Where the app only shows the browser's own pictures, a move
back that ends at or past where the page comes to rest is the browser's elastic
overscroll springing back, a note. The lock page must not move at all; a recording that
sends pictures only on change may then hold a single one. Where the app
predicts, each burst of turns must move the picture within one display frame
(plus one recorded frame, as the recording only samples). Writes a report next to
the frames and exits 1 when any recording fails or none was found.
"""
import json
import shutil
import subprocess
import sys
from pathlib import Path

# Largest move between two recorded frames, in screen pixels.
SEARCH = 200
# Moves smaller than this against the wheel are codec noise, not a jump back.
BACKWARD_SLACK = 3
# Share of compared rows that may disagree for a frame to count as the same page.
MISMATCH = 0.12
# Stripes are at most 40 rows, so a stripe-free run longer than this at an edge is blank.
BLANK_EDGE = 64
# One display frame at 60 Hz, in milliseconds.
DISPLAY_FRAME_MS = 1000 / 60
# A gap between wheel turns this long, in seconds, starts a new burst.
BURST_GAP = 0.5


def magick():
    tool = shutil.which("magick") or shutil.which("convert")
    if tool is None:
        sys.exit("ImageMagick is required")
    return tool


def column(tool, png, x, top, height):
    data = subprocess.run(
        [tool, str(png), "-crop", f"1x{height}+{x}+{top}", "+repage",
         "-colorspace", "gray", "-depth", "8", "gray:-"],
        check=True, capture_output=True, timeout=60).stdout
    if len(data) != height:
        raise RuntimeError(f"{png.name}: expected {height} rows, read {len(data)}")
    return data


def levels(values):
    ordered = sorted(values)
    return ordered[len(ordered) * 15 // 100], ordered[len(ordered) * 85 // 100]


def bits(values, middle):
    number = 0
    for row, value in enumerate(values):
        if value > middle:
            number |= 1 << row
    return number


def best_move(previous, current, height):
    """The move s with current[r] == previous[r + s] over the middle rows: s > 0
    means the page moved up, as it does when scrolled down."""
    low, high = SEARCH + 10, height - SEARCH - 10
    if high - low < 60:
        raise RuntimeError(f"page area of {height} rows is too short to compare")
    mask = ((1 << (high - low)) - 1) << low
    best = None
    for move in range(-SEARCH, SEARCH + 1):
        shifted = previous >> move if move >= 0 else previous << -move
        wrong = ((shifted ^ current) & mask).bit_count()
        if best is None or (wrong, abs(move)) < (best[1], abs(best[0])):
            best = (move, wrong)
    return best[0], best[1] / (high - low)


def still_band(values):
    """The grey sticky header's first and end rows near the top (a few rows of window may sit
    above the page); grey sits between the stripes' black and white."""
    grey = lambda row: 60 <= values[row] <= 200
    start = next((row for row in range(min(16, len(values))) if grey(row)), None)
    if start is None:
        return 0, 0
    end = start
    while end < len(values) and grey(end):
        end += 1
    return start, end


def dark_rows(values, middle, start):
    """The first and last rows at or below start that show a dark stripe."""
    dark = [row for row in range(start, len(values)) if values[row] < middle]
    return (dark[0], dark[-1]) if dark else (None, None)


def first_moves(frames, steps_by_frame, wheels):
    """Milliseconds from the first turn of each burst to the first frame that moved its way."""
    bursts, last = [], None
    for wheel in wheels:
        if last is None or wheel["t"] - last > BURST_GAP:
            bursts.append(wheel)
        last = wheel["t"]
    found = []
    for wheel in bursts:
        heading = 1 if wheel["dy"] > 0 else -1
        # A move after the turn was sent counts, timed from when the app had it.
        reply = next((frame["t"] for index, frame in enumerate(frames)
                      if frame["t"] >= sent(wheel) and steps_by_frame.get(index, 0) * heading > 0), None)
        found.append(None if reply is None else round(max(0, reply - wheel["t"]) * 1000, 1))
    return found


def sent(wheel):
    return wheel.get("sent", wheel["t"])


def analyse(directory, tool):
    meta = json.loads((directory / "meta.json").read_text())
    # Pictures may be written out of order; their times say when each was shown.
    frames = sorted(meta["frames"], key=lambda frame: frame["t"])
    wheels = sorted(meta["wheels"], key=sent)
    x, top, height = int(meta["x"]), int(meta["top"]), int(meta["height"])
    page, predicts = meta.get("page", "long"), bool(meta.get("predicts"))
    problems, notes = [], []
    # The lock page never changes, so a recording made of changes may hold one picture.
    if len(frames) < (1 if page == "lock" else 10) or not wheels:
        problems.append(f"only {len(frames)} frames and {len(wheels)} wheels recorded")
        return {"directory": str(directory), "source": meta.get("source"), "page": page,
                "problems": problems}
    columns = [column(tool, directory / frame["file"], x, top, height) for frame in frames]
    first_wheel = sent(wheels[0])
    before = [i for i, frame in enumerate(frames) if frame["t"] < first_wheel] or [0]
    reference = columns[before[-1]]
    dark0, light0 = levels(reference)
    if light0 - dark0 < 80:
        problems.append(f"the page before scrolling shows no stripes (levels {dark0}..{light0})")
    middle = (dark0 + light0) / 2
    header_start, band = still_band(reference)
    if band - header_start < 20:
        header_start = band = 0
    if page == "sticky" and band == 0:
        problems.append("no sticky header at the top before scrolling")
    top0, bottom0 = dark_rows(reference, middle, band)
    if top0 is None:
        problems.append("the page before scrolling has no dark stripe")
        top0, bottom0 = band, height - 1
    # Direction in force at a time: the last wheel's from when it was sent, held until
    # the next one.
    def direction(t):
        current = 0
        for wheel in wheels:
            if sent(wheel) <= t:
                current = 1 if wheel["dy"] > 0 else -1
        return current

    steps, offset, largest, moved, backward = [], 0, 0, {}, []
    totals = {"down": 0, "up": 0}
    previous = bits(columns[0], middle)
    for index in range(1, len(frames)):
        frame, values = frames[index], columns[index]
        dark, light = levels(values)
        label = f"{frame['file']} (+{(frame['t'] - first_wheel) * 1000:.0f} ms)"
        if light < light0 - 18:
            problems.append(f"{label}: dimmed, light level {light} against {light0}")
        if light - dark < (light0 - dark0) // 2:
            problems.append(f"{label}: no stripes (levels {dark}..{light}): a flash or blank frame")
            continue
        if band:
            header = [abs(values[row] - reference[row]) for row in range(header_start + 2, band - 2)]
            if sum(header) / len(header) > 20:
                problems.append(f"{label}: the sticky header moved or vanished")
        first, last = dark_rows(values, middle, band)
        if first is None or first - top0 > BLANK_EDGE:
            problems.append(f"{label}: blank band at the top edge (first stripe at row {first})")
        if last is None or bottom0 - last > BLANK_EDGE:
            problems.append(f"{label}: blank band at the bottom edge (last stripe at row {last})")
        current = bits(values, middle)
        move, wrong = best_move(previous, current, height)
        previous = current
        if wrong > MISMATCH:
            problems.append(f"{label}: matches no nearby picture ({wrong:.0%} rows differ)")
            continue
        offset += move
        moved[index] = move
        largest = max(largest, abs(move))
        if move > 0:
            totals["down"] += move
        elif move < 0:
            totals["up"] -= move
        heading = direction(frame["t"])
        if heading and move * heading < -BACKWARD_SLACK:
            backward.append((label, move, offset, heading, frame["t"]))
        if page == "lock" and abs(move) > BACKWARD_SLACK:
            problems.append(f"{label}: moved {move} px while the page's scrolling is off")
        steps.append([round((frame["t"] - first_wheel) * 1000), move, offset])
    for label, move, after, heading, t in backward:
        # Where the page rests once this direction's wheels stop: the offset at the last
        # frame before a wheel the other way, or at the end.
        turn = next((sent(wheel) for wheel in wheels if sent(wheel) > t and (1 if wheel["dy"] > 0 else -1) != heading), None)
        rest = next((step[2] for step in reversed(steps) if turn is None or step[0] < (turn - first_wheel) * 1000), after)
        if not predicts and (after - rest) * heading >= -BACKWARD_SLACK:
            notes.append(f"{label}: sprang back {abs(move)} px toward where the page rests (the browser's overscroll)")
        else:
            problems.append(f"{label}: moved {abs(move)} px against the wheel")
    if page == "lock" and len(frames) < 10:
        notes.append(f"the picture never changed ({len(frames)} recorded)")
    duration = frames[-1]["t"] - frames[0]["t"]
    per_second = (len(frames) - 1) / duration if duration > 0 else 0
    if page != "lock" and totals["down"] < 50:
        problems.append(f"the wheel moved the page only {totals['down']} px down")
    replies = first_moves(frames, moved, wheels) if page != "lock" else []
    if predicts and page in ("long", "sticky", "bottom"):
        if per_second < 30:
            notes.append(f"input-to-motion not judged: the recording has {per_second:.0f} frames a second")
        else:
            allowed = DISPLAY_FRAME_MS + 1000 / per_second
            for reply in replies:
                if reply is None or reply > allowed:
                    problems.append(f"a burst of turns first moved the picture after {reply} ms, "
                                    f"over one display frame ({allowed:.0f} ms with the recording's own frame)")
    return {
        "directory": str(directory), "source": meta.get("source"), "page": page,
        "predicts": predicts, "frames": len(frames),
        "frames_per_second": round(per_second, 1) if per_second else None,
        "wheels": len(wheels), "first_move_ms": replies,
        "moved_down_px": totals["down"], "moved_up_px": totals["up"], "largest_step_px": largest,
        "page_levels": [dark0, light0], "sticky_rows": band, "steps_ms_move_offset": steps,
        "notes": notes, "problems": problems,
    }


def main():
    roots = [Path(argument) for argument in sys.argv[1:]]
    if not roots:
        sys.exit(__doc__)
    tool = magick()
    directories = sorted({path for root in roots for path in root.rglob("*scroll-frames")
                          if (path / "meta.json").is_file()})
    if not directories:
        print("No recorded scroll found under", ", ".join(map(str, roots)))
        return 1
    failed = False
    for directory in directories:
        try:
            report = analyse(directory, tool)
        except Exception as error:
            report = {"directory": str(directory), "problems": [f"analysis failed: {error}"]}
        (directory.parent / f"{directory.name}-report.json").write_text(json.dumps(report, indent=1))
        summary = {key: value for key, value in report.items() if key != "steps_ms_move_offset"}
        print(json.dumps(summary, indent=1))
        failed |= bool(report["problems"])
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
