"""Input and private session configuration shared by Linux capture scripts."""
import json
from os import fsencode
from urllib.parse import quote_from_bytes
from xml.sax.saxutils import escape


def read_actions(parser, path, max_actions):
    limit = 512 * 1024
    try:
        with path.open("rb") as source:
            data = source.read(limit + 1)
        if len(data) > limit:
            parser.error(f"{path}: action file must be at most 512 KiB")
        actions = json.loads(data.decode("utf-8"))
    except (OSError, ValueError, RecursionError) as error:
        parser.error(f"{path}: invalid action file: {error}")
    if not isinstance(actions, list) or len(actions) > max_actions:
        parser.error(f"{path}: expected a list of at most {max_actions} actions")
    return actions, data


def action_arguments(parser, action, max_chars):
    text = action.get("text")
    if (not isinstance(text, str) or not 0 < len(text) <= max_chars
            or "\0" in text or any(0xD800 <= ord(c) <= 0xDFFF for c in text)):
        parser.error(f"Type/key actions require 1–{max_chars} valid text characters")
    if action["kind"] == "type":
        return [text]
    keys = text.split()
    if not 1 <= len(keys) <= 128:
        parser.error("Key actions require 1–128 chords")
    return keys


def unix_bus_address(key, path):
    # URI quoting also leaves ~ unescaped, but D-Bus does not allow it.
    value = quote_from_bytes(fsencode(path), safe="/-_.*").replace("~", "%7E")
    return f"unix:{key}={value}"


def write_private_bus_config(config, runtime):
    listen = escape(unix_bus_address("tmpdir", runtime))
    config.write_text(
        f'<busconfig><type>session</type><listen>{listen}</listen>'
        '<policy context="default"><allow send_destination="*"/>'
        '<allow receive_sender="*"/><allow own="*"/></policy></busconfig>'
    )
