"""Split an alpha sprite sheet into square yyDraw object PNGs (requires Pillow)."""

import argparse
from pathlib import Path
import re

from PIL import Image, ImageFilter


def cell_edges(length, count, cuts):
    if cuts is None:
        return [length * i // count for i in range(count + 1)]
    if len(cuts) != count - 1 or sorted(set(cuts)) != cuts:
        raise ValueError("provide one increasing pixel coordinate per interior cell boundary")
    if cuts and (cuts[0] <= 0 or cuts[-1] >= length):
        raise ValueError("cell boundaries must be inside the sheet")
    return [0, *cuts, length]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("sheet", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("columns", type=int)
    parser.add_argument("rows", type=int)
    parser.add_argument("names", nargs="+")
    parser.add_argument("--column-cuts", nargs="+", type=int, metavar="X")
    parser.add_argument("--row-cuts", nargs="+", type=int, metavar="Y")
    parser.add_argument(
        "--clean-alpha",
        action="store_true",
        help="remove faint background pixels away from the visible silhouette",
    )
    args = parser.parse_args()
    if args.columns < 1 or args.rows < 1 or len(args.names) != args.columns * args.rows:
        parser.error("provide one name per cell, in row-major order")
    if len(set(args.names)) != len(args.names) or any(
        not re.fullmatch(r"[a-z0-9]+(?:-[a-z0-9]+)*", name) for name in args.names
    ):
        parser.error("names must be unique lowercase asset IDs")
    paths = [args.output / f"{name}.png" for name in args.names]
    if any(path.exists() for path in paths):
        parser.error("an output already exists")

    finished = []
    with Image.open(args.sheet) as source:
        sheet = source.convert("RGBA")
        try:
            columns = cell_edges(sheet.width, args.columns, args.column_cuts)
            rows = cell_edges(sheet.height, args.rows, args.row_cuts)
        except ValueError as error:
            parser.error(str(error))
        for index, name in enumerate(args.names):
            row, column = divmod(index, args.columns)
            cell = sheet.crop(
                (
                    columns[column],
                    rows[row],
                    columns[column + 1],
                    rows[row + 1],
                )
            )
            alpha = cell.getchannel("A").point(lambda value: 255 if value >= 96 else 0)
            bounds = alpha.getbbox()
            if bounds is None:
                parser.error(f"{name}: empty cell")
            left, top, right, bottom = bounds
            if min(left, top, cell.width - right, cell.height - bottom) < 4:
                parser.error(f"{name}: check transparency or a sprite touching a cell edge")
            cell = cell.crop(
                (
                    max(0, left - 4),
                    max(0, top - 4),
                    min(cell.width, right + 4),
                    min(cell.height, bottom + 4),
                )
            )
            cell.thumbnail((320, 320), Image.Resampling.LANCZOS)
            frame = Image.new("RGBA", (384, 384))
            frame.paste(cell, ((384 - cell.width) // 2, (384 - cell.height) // 2))
            if args.clean_alpha:
                foreground = frame.getchannel("A").point(
                    lambda value: 255 if value >= 96 else 0
                )
                nearby = foreground.filter(ImageFilter.MaxFilter(7))
                frame = Image.composite(frame, Image.new("RGBA", frame.size), nearby)
            finished.append(frame)

    args.output.mkdir(parents=True, exist_ok=True)
    for path, frame in zip(paths, finished, strict=True):
        with path.open("xb") as output:
            frame.save(output, format="PNG", optimize=True)


if __name__ == "__main__":
    main()
