"""The on-disk layout of cache/archetypes.json."""
import json
import re


def library_json(models):
    """Keep the fields on separate lines, with the 169 hand weights inline."""
    text = json.dumps(models, ensure_ascii=False, allow_nan=False, indent=0, separators=(',', ':'))
    # indent=0 puts a newline between elements. Keep those around objects,
    # before keys and strings, and before the library's closing bracket.
    # Newlines in strings are already escaped.
    return re.sub(r'\n(?![{}"]|\]$)', '', text)
