"""Build a blinded sheet from graph-layout layout --candidates captures, or score its export."""
import argparse
import hashlib
import json
import math
from pathlib import Path
import random
from xml.etree import ElementTree as ET


def digest(data):
    return hashlib.sha256(data).hexdigest()


def locations(svg):
    root = ET.fromstring(svg)
    w, h = map(float, [root.get("width"), root.get("height")])
    result = {}
    for g in root.findall(".//{*}g[@data-node-id]"):
        t = g.find("{*}text")
        if t is not None and "x" in t.attrib and "y" in t.attrib:
            result[g.get("data-node-id")] = complex(float(t.get("x"))/w, float(t.get("y"))/h)
    return result, w, h


def difference(first, second):
    a, w, h = first
    b, v, k = second
    ids = a.keys() & b.keys()
    return (sum(abs(a[i]-b[i]) for i in ids)/max(1, len(ids))
            + 0.15*(abs(math.log(w/v))+abs(math.log(h/k))))


def tracing_task(svg, rng):
    root = ET.fromstring(svg)
    labels = {g.get("data-node-id"): " ".join(" ".join(g.itertext()).split())
              for g in root.findall(".//{*}g[@data-node-id]")}
    outgoing = {}
    for edge in root.findall(".//{*}g[@data-edge-directed='true']"):
        src, dst = edge.get("data-edge-src"), edge.get("data-edge-dst")
        outgoing.setdefault(src, set()).add(dst)
        path = edge.find("{*}path")
        if path is not None and path.get("marker-start"):
            outgoing.setdefault(dst, set()).add(src)
    unique = {node: label for node, label in labels.items() if label and len(label) < 80
              and list(labels.values()).count(label) == 1}
    possible = [(unique[src], unique[dst]) for src, dests in outgoing.items() if len(dests) == 1
                for dst in dests if src != dst and src in unique and dst in unique]
    if not possible:
        return None
    src, dst = rng.choice(sorted(possible))
    distractors = sorted(set(unique.values()) - {src, dst})
    if not distractors:
        return None
    options = [dst, *rng.sample(distractors, min(3, len(distractors)))]
    rng.shuffle(options)
    return dict(source=src, answer=dst, options=options)


def build(args):
    rng = random.Random(args.seed)
    groups, key = [], {}
    out = args.output
    out.mkdir(parents=True, exist_ok=True)
    holdout = set(args.holdout)
    if not holdout.issubset(args.groups):
        raise ValueError("Holdout IDs must belong to this sheet")
    for group in args.groups:
        folder = args.captures/group
        records = json.loads((folder/"candidates.json").read_text())
        winner = (folder/"winner.svg").read_bytes()
        choices = [(r, (folder/r["file"]).read_bytes()) for r in records]
        selected = next(r for r, svg in choices if svg == winner)
        choices = [(r, svg) for r, svg in choices if svg != winner]
        views = {r["file"]: locations(svg) for r, svg in choices}
        chosen = [("selected", selected, winner)]
        near = [(r, svg) for r, svg in choices if all(x <= y for x, y in zip(r["defects"], selected["defects"]))]
        if choices:
            compact, svg = min(near or choices, key=lambda entry: entry[0]["area"])
            chosen.append(("rejected", compact, svg))
            choices = [(r, data) for r, data in choices if r != compact]
        if choices:
            refs = [locations(svg) for _, _, svg in chosen]
            diverse, svg = max(choices, key=lambda entry: min(difference(views[entry[0]["file"]], v) for v in refs))
            chosen.append(("rejected", diverse, svg))
        tala = (Path("examples/svgs")/(group+"_tala.svg") if group.isdigit()
                else Path("tests/fixtures/tala-layouts")/group/"tala.svg")
        chosen.append(("reference", {}, tala.read_bytes()))
        rng.shuffle(chosen)
        assets, options = [], {}
        for kind, record, svg in chosen:
            filename = digest(svg)[:24]+".svg"
            (out/filename).write_bytes(svg)
            assets.append(filename)
            options[filename] = dict(kind=kind, **record)
        task = tracing_task(winner, rng)
        trace = None
        if task:
            trace = dict(source=task["source"], options=task["options"], asset=rng.choice(assets))
        groups.append(dict(id=group, assets=assets, trace=trace))
        key[group] = dict(options=options, task=task, holdout=group in holdout)
    rng.shuffle(groups)
    data = json.dumps(groups, ensure_ascii=True).replace("<", r"\u003c")
    version = digest((data + json.dumps(sorted(holdout))).encode())
    template = Path(__file__).with_name("candidate_review.html").read_text()
    (out/"index.html").write_text(template.replace("/*GROUPS*/", data).replace("/*VERSION*/", version))
    (out/"key.json").write_text(json.dumps(dict(version=version, groups=key), indent=2))


def report(args):
    votes, key = (json.loads(f.read_text()) for f in [args.votes, args.key])
    if votes["version"] != key["version"]:
        raise ValueError("Export and review key belong to different sheets")
    rows = []
    for group, vote in votes["answers"].items():
        info = key["groups"][group]
        if info.get("holdout", False) != args.holdout:
            continue
        options = info["options"]
        ranks = vote["ranks"]
        if set(ranks) != set(options) or any(type(v) is not int or not 1 <= v <= len(ranks) for v in ranks.values()):
            raise ValueError(f"Invalid ranking for {group}")
        engines = [a for a in options if options[a]["kind"] != "reference"]
        best = min(ranks.values())
        engine_best = min(ranks[a] for a in engines)
        winner = next(a for a in engines if options[a]["kind"] == "selected")
        # Replay on exactly the drawings the reviewer saw. Keep the incumbent on area ties.
        equivalent = [a for a in engines if options[a]["defects"] == options[winner]["defects"]]
        compact = min(equivalent, key=lambda a: (options[a]["area"], a != winner))
        rows.append(dict(group=group, engine_among_overall_best=engine_best == best,
                         selected_rank=ranks[winner], compact_same_defects_rank=ranks[compact],
                         compact_among_best_engines=ranks[compact] == engine_best,
                         selected_among_best_engines=ranks[winner] == engine_best,
                         all_tied=len(set(ranks.values())) == 1, note=vote.get("note","")))
    print(json.dumps(dict(split="holdout" if args.holdout else "development",
                          reviewed=len(rows), total=sum(g.get("holdout", False) == args.holdout for g in key["groups"].values()),
                          engine_among_overall_best=sum(r["engine_among_overall_best"] for r in rows),
                          selected_among_best_engines=sum(r["selected_among_best_engines"] for r in rows),
                          compact_among_best_engines=sum(r["compact_among_best_engines"] for r in rows),
                          groups=rows, traces=[dict(group=g, kind=key["groups"][g]["options"][t["asset"]]["kind"],
                          correct=t["answer"] == key["groups"][g]["task"]["answer"], seconds=t["seconds"])
                          for g,t in votes.get("traces",{}).items() if key["groups"][g].get("holdout", False) == args.holdout]), indent=2))


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    commands = p.add_subparsers(required=True)
    b = commands.add_parser("build")
    b.add_argument("captures", type=Path)
    b.add_argument("output", type=Path)
    b.add_argument("groups", nargs="+")
    b.add_argument("--holdout", nargs="*", default=[], help="Diagram IDs reserved for validation")
    b.add_argument("--seed", default="layout-review-1")
    b.set_defaults(run=build)
    r = commands.add_parser("report")
    r.add_argument("key",type=Path)
    r.add_argument("votes",type=Path)
    r.add_argument("--holdout", action="store_true", help="Score only reserved diagrams")
    r.set_defaults(run=report)
    args = p.parse_args()
    args.run(args)
