# /// script
# dependencies = ["svgpathtools==1.7.2", "numpy"]
# ///
"""Audit rendered engine SVGs. Run with uv run scripts/audit_endpoints.py FILE ..."""
import argparse
import json
from collections import Counter
from pathlib import Path
from xml.etree import ElementTree as ET

import numpy as np
from svgpathtools import Line, parse_path
from svgpathtools.svg_to_paths import ellipse2pathd, polygon2pathd, rect2pathd


def outline(element):
    tag = element.tag.split("}")[-1]
    convert = {"ellipse": ellipse2pathd, "circle": ellipse2pathd,
               "polygon": polygon2pathd, "rect": rect2pathd}
    d = element.get("d") if tag == "path" else convert[tag](element.attrib)
    # Sample curves independently of the engine. Lines use exact segment distances.
    lines = []
    for segment in parse_path(d):
        steps = np.linspace(0, 1, 2 if isinstance(segment, Line) else 65)
        points = [segment.point(t) for t in steps]
        lines.extend(zip(points, points[1:]))
    line = np.array(lines)
    return tag, line[:, 0], line[:, 1] - line[:, 0]


def marker_geometry(marker, source):
    """Measure the current SVG emitter's filled triangular marker in user units."""
    if marker is None:
        raise ValueError("missing marker definition")
    orientations = ("auto-start-reverse",) if source else ("auto", "auto-start-reverse")
    if marker.get("orient") not in orientations:
        raise ValueError("marker faces away from terminal tangent")
    if marker.get("markerUnits") != "userSpaceOnUse":
        raise ValueError("unexpected marker units")
    _, _, width, height = map(float, marker.get("viewBox").split())
    scale = min(float(marker.get("markerWidth")) / width,
                float(marker.get("markerHeight")) / height)
    shape = marker.find("{*}path")
    points = {s.start for s in parse_path(shape.get("d"))} if shape is not None else set()
    if len(points) != 3 or scale <= 0:
        raise ValueError("missing visible triangular marker")
    base1, base2, apex = sorted(points, key=lambda p: (p.real, p.imag))
    if base1.real != base2.real or apex.real <= base1.real or not base1.imag < apex.imag < base2.imag:
        raise ValueError("marker does not point along the shaft")
    anchor = complex(float(marker.get("refX")), float(marker.get("refY")))
    return (apex - anchor) * scale, (apex.real - base1.real) * scale


def audit(file, totals, failures, tolerance):
    root = ET.parse(file).getroot()
    markers = {m.get("id"): m for m in root.findall(".//{*}marker")}
    ports = {}
    for dot in root.findall(".//{*}circle[@data-port-id]"):
        k = dot.get("data-port-node"), dot.get("data-port-id")
        ports.setdefault(k, []).append(complex(float(dot.get("cx")), float(dot.get("cy"))))
    nodes = {}
    for group in root.findall(".//{*}g"):
        name = group.get("data-node-id") or group.get("data-container-id")
        if name:
            shape = next((e for e in group if e.tag.split("}")[-1] in
                          ("circle", "ellipse", "polygon", "rect", "path")), None)
            if shape is not None:
                nodes[name] = outline(shape)
    for g in root.findall(".//{*}g[@data-edge-id]"):
        path = g.find("{*}path")
        segments = [s for s in parse_path(path.get("d")) if s.start != s.end]
        if not segments:
            failures.append(dict(file=str(file), edge=g.get("data-edge-id"), issue="empty path"))
            continue
        for source, side, seg in [(True, "src", segments[0]), (False, "dst", segments[-1])]:
            node = nodes.get(g.get("data-edge-" + side))
            if node is None:
                totals["unpainted or missing outline"] += 1
                continue
            kind, starts, vectors = node
            tip = seg.start if source else seg.end
            attachment = "named" if g.get("data-" + side + "-port") else "implicit"
            key = f"{kind}/{attachment}/{side}"
            totals[key] += 1
            if attachment == "named" and ports:
                port_key = g.get("data-edge-" + side), g.get("data-" + side + "-port")
                if not any(abs(tip-pos) <= tolerance for pos in ports.get(port_key, [])):
                    failures.append(dict(file=str(file), edge=g.get("data-edge-id"), key=key,
                                         issue="misses named port dot"))
            marker = path.get("marker-start" if source else "marker-end")
            if not source and g.get("data-edge-directed") == "true" and not marker:
                failures.append(dict(file=str(file), edge=g.get("data-edge-id"), key=key,
                                     issue="directed edge missing marker"))
            if marker:
                try:
                    offset, size = marker_geometry(markers.get(marker[5:-1]), source)
                except ValueError as error:
                    failures.append(dict(file=str(file), edge=g.get("data-edge-id"), key=key,
                                         issue=str(error)))
                    continue
                direction = seg.unit_tangent(0 if source else 1) * (-1 if source else 1)
                tip += direction * offset
                if not isinstance(seg, Line) or seg.length()+0.05 < size:
                    failures.append(dict(file=str(file), edge=g.get("data-edge-id"), key=key,
                                         issue="marker crowds bend"))
            # Probe the approach on the outside of the silhouette. The signed
            # winding count handles composite paths such as cylinder outlines.
            toward = seg.unit_tangent(0 if source else 1) * (-1 if source else 1)
            probe = tip - toward * min(1.0, seg.length() * 0.5)
            ends = starts + vectors
            cross = vectors.real*(probe.imag-starts.imag) - vectors.imag*(probe.real-starts.real)
            winding = (np.count_nonzero((starts.imag <= probe.imag) & (ends.imag > probe.imag) & (cross > 0))
                       - np.count_nonzero((starts.imag > probe.imag) & (ends.imag <= probe.imag) & (cross < 0)))
            if winding:
                failures.append(dict(file=str(file), edge=g.get("data-edge-id"), key=key,
                                     issue="approach inside outline"))
            valid = abs(vectors) > 1e-8
            u = vectors[valid]
            delta = tip - starts[valid]
            dist = float(min(abs(delta - u*np.clip((delta*u.conjugate()).real/abs(u)**2, 0, 1))))
            if dist > tolerance:
                failures.append(dict(file=str(file), edge=g.get("data-edge-id"), key=key,
                                     issue="detached", distance=round(dist, 2)))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("files", nargs="+", type=Path)
    parser.add_argument("--tolerance", type=float, default=0.25)
    args = parser.parse_args()
    totals, failures = Counter(), []
    for file in args.files:
        audit(file, totals, failures, args.tolerance)
    print(json.dumps(dict(files=len(args.files), endpoints=totals, failures=failures), indent=2))
    raise SystemExit(bool(failures))
