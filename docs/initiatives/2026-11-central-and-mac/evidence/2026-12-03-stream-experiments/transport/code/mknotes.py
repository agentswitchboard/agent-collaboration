#!/usr/bin/env python3
"""Assembles the notes file from the hand-written pieces and the tables report.py computes from out/."""
import contextlib, io, os, sys
import report

HERE = os.path.dirname(os.path.abspath(__file__))


def table(fn):
    buf = io.StringIO()
    with contextlib.redirect_stdout(buf):
        fn()
    return buf.getvalue()


def piece(name):
    return open(os.path.join(HERE, name)).read().rstrip() + "\n\n"


out = piece("notes-head.md")
out += piece("notes-summary.md")
out += "## Results\n\n"
out += table(report.t1) + piece("notes-t1.md")
out += table(report.t2) + piece("notes-t2.md")
out += table(report.t3) + piece("notes-t3.md")
out += table(report.t4a) + piece("notes-t4.md")
out += table(report.t4b) + piece("notes-t4b.md")
out += table(report.idle) + piece("notes-idle.md")
out += piece("notes-tail.md")
open(sys.argv[1], "w").write(out)
print("wrote", sys.argv[1], len(out), "bytes")
