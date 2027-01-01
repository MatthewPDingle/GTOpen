"""Install or validate the optional three-seat data file using only Python 3."""
import argparse
import hashlib
import struct
from pathlib import Path
from zipfile import ZipFile

SIZE = 42_577_868
SHA = "923a07db66d146c3b0a173247e35facf92a20e2bb4ca136d72172b24e2ef2e97"
DEFAULT = Path("cache/preflop_order3.bin")
ROW = struct.Struct("<13I")
BOARDS = 1_370_754


def check(data):
    if len(data) != SIZE or hashlib.sha256(data).hexdigest() != SHA:
        raise SystemExit("Incorrect three-seat file or mismatched archive pair.")


def unpack(archive):
    with ZipFile(archive) as z:
        info = z.getinfo("order3.planes")
        if info.file_size != SIZE - 8:
            raise SystemExit("Incorrect byte plane size.")
        planes = z.read(info)
    rows = bytearray(len(planes))
    stride = len(rows) // ROW.size
    for i in range(ROW.size):
        rows[i::ROW.size] = planes[i * stride:(i + 1) * stride]
    data = bytearray(b"GTO3ORD1")
    for mass, *counts in ROW.iter_unpack(rows):
        # All deals in this table group into orbits with a common factor.
        # All thirteen counts sum to mass times the number of common boards.
        factor = 4 if mass == 64 else 12
        values = [x * factor for x in counts]
        data.extend(ROW.pack(*values, mass * BOARDS - sum(values)))
    return data


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--file", type=Path, default=DEFAULT,
                        help="data file (default cache/preflop_order3.bin)")
    parser.add_argument("--install", type=Path, metavar="ZIP",
                        help="install the compact data archive directly from the ZIP")
    args = parser.parse_args()
    if args.install:
        data = unpack(args.install)
        check(data)
        if not args.file.exists():
            args.file.parent.mkdir(parents=True, exist_ok=True)
            with args.file.open("xb") as f:
                f.write(data)
    check(args.file.read_bytes())
    print(f"OK  {SHA}  {args.file}")


if __name__ == "__main__":
    main()
