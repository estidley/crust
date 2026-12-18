"""Draws docs/measurements.json as a chart, for light and dark pages."""

import json
from html import escape

from compare import REPO

RESULTS = REPO / "docs/measurements.json"
CHARTS = REPO / "assets/charts"
VERSIONS = {"chromium": "Chromium version", "rust": "All-Rust version"}
PANELS = [
    ("Time", "milliseconds", "ms", ["Window opens", "First page is done", "Script test"]),
    (
        "Memory",
        "megabytes",
        "MB",
        ["example.com", "Hacker News", "The Rust book", "A GitHub page", "A page with workers"],
    ),
]
# The colors of a pair can be told apart with any kind of color vision.
LOOKS = {
    "light": {
        "text": "#1f2328",
        "quiet": "#59636e",
        "line": "#d1d9e0",
        "chromium": "#257de0",
        "rust": "#c86e31",
    },
    "dark": {
        "text": "#f0f6fc",
        "quiet": "#9198a1",
        "line": "#3d444d",
        "chromium": "#5b8fd0",
        "rust": "#d9742b",
    },
}
FONT = "-apple-system, 'Segoe UI', 'Noto Sans', Helvetica, Arial, sans-serif"
WIDTH = 760
LEFT = 170
LONGEST = 500
BAR = 14
GAP = 2
ROW = 2 * BAR + GAP + 16


def bar(x, y, length, color):
    """A bar that starts straight and ends round."""
    round_ = min(4, length / 2)
    return (
        f'<path fill="{color}" d="M{x} {y}h{length - round_:.1f}a{round_} {round_} 0 0 1 '
        f'{round_} {round_}v{BAR - 2 * round_}a{round_} {round_} 0 0 1 -{round_} {round_}'
        f'h-{length - round_:.1f}z"/>'
    )


def text(x, y, words, color, size=14, extra=""):
    return f'<text x="{x}" y="{y}" fill="{color}" font-size="{size}"{extra}>{escape(words)}</text>'


def draw(results, look):
    parts, y = [], 14
    x = LEFT
    for name, label in VERSIONS.items():
        parts.append(f'<rect x="{x}" y="{y - 10}" width="12" height="12" rx="3" fill="{look[name]}"/>')
        parts.append(text(x + 18, y, label, look["text"]))
        x += 160
    parts.append(text(WIDTH, y, "Shorter is better", look["quiet"], extra=' text-anchor="end"'))
    y += 32
    for title, kind, unit, rows in PANELS:
        most = max(results[kind][row][name]["middle"] for row in rows for name in VERSIONS)
        parts.append(text(0, y, title, look["text"], 16, ' font-weight="600"'))
        y += 14
        top = y
        for row in rows:
            y += 8
            middle = y + BAR + GAP / 2 + 5
            parts.append(text(LEFT - 12, middle, row, look["quiet"], extra=' text-anchor="end"'))
            for name in VERSIONS:
                value = results[kind][row][name]["middle"]
                length = value / most * LONGEST
                parts.append(bar(LEFT, y, length, look[name]))
                label = f"{value} {unit}"
                parts.append(text(LEFT + round(length) + 8, y + BAR - 2, label, look["text"], 13))
                y += BAR + GAP
            y += ROW - 2 * (BAR + GAP) - 8
        parts.append(f'<path stroke="{look["line"]}" d="M{LEFT - 0.5} {top}V{y}"/>')
        y += 36
    height = y - 28
    body = "\n".join(parts)
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {WIDTH} {height}" '
        f'width="{WIDTH}" height="{height}" role="img" font-family="{FONT}">\n'
        f"<title>Both versions of Crust, measured on {results['date']}</title>\n{body}\n</svg>\n"
    )


def main():
    results = json.loads(RESULTS.read_text("utf8"))
    CHARTS.mkdir(parents=True, exist_ok=True)
    for name, look in LOOKS.items():
        path = CHARTS / f"measurements-{name}.svg"
        path.write_text(draw(results, look), encoding="utf8", newline="\n")
        print(path.relative_to(REPO))


if __name__ == "__main__":
    main()
