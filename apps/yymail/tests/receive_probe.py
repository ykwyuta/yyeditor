"""Record the UTF-8 JSON delivered by the receive hook test."""

import argparse
import json
from pathlib import Path
import sys
from time import sleep


parser = argparse.ArgumentParser()
parser.add_argument("output", type=Path)
parser.add_argument("--retry-marker", type=Path)
parser.add_argument("--guard", type=Path)
args = parser.parse_args()
event = json.load(sys.stdin.buffer)
if args.retry_marker and not args.retry_marker.exists():
    args.retry_marker.touch()
    sys.exit(17)

if args.guard:
    with args.guard.open("x", encoding="utf-8") as running:
        running.write(event["event_id"])
try:
    if args.guard:
        sleep(0.7)
    with args.output.open("a", encoding="utf-8") as output:
        output.write(json.dumps(event, ensure_ascii=False) + "\n")
finally:
    if args.guard:
        args.guard.unlink()
