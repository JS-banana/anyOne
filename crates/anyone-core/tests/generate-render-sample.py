#!/usr/bin/env python3
"""Regenerate the synthetic Metal rendering fixture (no process/terminal IO)."""
from pathlib import Path

ESC = "\x1b["


def sgr(params, text):
    return f"{ESC}{params}m{text}{ESC}0m"


lines = [
    "",
    "  " + sgr("1", "anyOne · Metal terminal sampler"),
    "",
    "  ANSI 16   " + "".join(sgr(code, "    ") for code in [*range(40, 48), *range(100, 108)]),
    "  ANSI 256  " + "".join(sgr(f"48;5;{index}", "  ") for index in range(16, 68, 2)),
    "  Truecolor " + "".join(sgr(f"48;2;{4*i};{100+i};{249-5*i}", "  ") for i in range(32)),
    "",
    "  " + "  ".join(sgr(code, name) for code, name in [
        ("1", "Bold"), ("3", "Italic"), ("1;3", "Bold italic"), ("2", "Faint"),
        ("7", "Inverse"), ("9", "Strike"), ("53", "Overline"), ("8;48;5;60", "Hidden")]),
    "  " + "  ".join(sgr(f"4:{i};38;2;147;216;245", name) for i, name in enumerate(
        ["Single underline", "Double underline", "Curly underline", "Dotted underline", "Dashed underline"], 1)),
    "",
    "  |012345678901234567| ← aligned columns",
    "  |中文English混排123|",
    "  |一二三四五六七八九|",
    "  |👩‍💻  🧑🏽‍🚀  ⚙️  🚀  🌈| ← emoji / ZWJ",
    "  |e\u0301 a\u0308 n\u0303             | ← combining marks",
    "",
    "  ╔══════════════════════════════╗    ┏━━━━━━━━━━━━┳━━━━━━━━━━━━┓",
    "  ║  ┌────────────┬───────────┐  ║    ┃   Heavy    ┃    box     ┃",
    "  ║  │  中文      │  English  │  ║    ┣━━━━━━━━━━━━╋━━━━━━━━━━━━┫",
    "  ║  ├────────────┼───────────┤  ║    ┃  ╭──────╮  ┃  ┄┄┄┄┄┄┄┄  ┃",
    "  ║  │  42        │  3.14159  │  ║    ┃  ╰──────╯  ┃  ╱╳╲       ┃",
    "  ║  └────────────┴───────────┘  ║    ┗━━━━━━━━━━━━┻━━━━━━━━━━━━┛",
    "  ╚══════════════════════════════╝",
    "",
    "  " + sgr("38;2;110;205;244", "▁▂▃▄▅▆▇█") + "  ░▒▓█  ▘▝▖▗ ▚▞▛▜▙▟  ▏▎▍▌▋▊▉█",
    "  " + sgr("48;2;62;106;161;38;2;255;255;255", "  anyOne  ")
    + sgr("38;2;62;106;161;48;2;63;141;111", "\ue0b0")
    + sgr("48;2;63;141;111;38;2;255;255;255", "  main  ")
    + sgr("38;2;63;141;111", "\ue0b0") + "     \ue0b1 \ue0b2 \ue0b3",
    "",
    "  cursor: Block" + f"{ESC}1D{ESC}2 q",
]

Path(__file__).with_name("fixtures").joinpath("render-sample.bin").write_bytes(
    (f"{ESC}2J{ESC}H{ESC}?2027h" + "\r\n".join(lines)).encode()
)
