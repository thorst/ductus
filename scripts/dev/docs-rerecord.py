"""Swap a docs page's ```text blocks for what a demo's transcript printed for the same commands.

    python3 scripts/dev/docs-rerecord.py docs/operate/releases.md release.txt promote.txt [--diff] [--write]

The transcripts come from `TRANSCRIPT=file bash scripts/demo-release.sh` and demo-promote.sh
(releases.md's blocks). A block's segment is a `$ command` line and what follows it up to the
next `$ ` line; it's matched to a transcript step by its command, first exactly, then with every
12-hex id masked (demo-promote's commits carry their time, so its release ids change every run;
demo-release's don't). The page keeps its own command line; the output is the transcript's, with
the temporary folder shown as `~/`, cut at the step's first blank line unless the page's segment
has one too. The swapped segments' ids are paired (old -> new) and the map is applied to the
rest of the page: prose that names a release says this run's id.

Printed: the id map, conflicts (an old id paired with two new ones: check by hand), each block
with no matching step (written by hand: leave it, or re-take it), each block with an elided `…`
line (by hand), and with --diff each swap's changes. Nothing is written without --write. Read the
diff after: a change beyond versions, times and ids is drift, worth a line in the commit.
"""
import difflib
import re
import sys

HEX = re.compile(r"\b[0-9a-f]{12}\b")
TMP = re.compile(r"/tmp/tmp\.[A-Za-z0-9]+/(integrations/)?(\.ductus/releases/)?")


def plain(s):
    """A command as the page and the transcript both have it: quotes, `env -u` and paths aside."""
    s = s.replace("env -u DUCTUS_DATABASE_URL ", "").replace('"', "")
    return TMP.sub("", s).replace("~/integrations/.ductus/releases/", "")


def masked(s):
    return HEX.sub("X", re.sub(r"release-demo-refused-\d+", "R", plain(s)))


def shown(s):
    """The transcript's temporary folder as the page shows it."""
    return re.sub(r"/tmp/tmp\.[A-Za-z0-9]+/", "~/", s).replace("/home/ann/integrations/", "~/integrations/")


def steps(path):
    out, cur = [], None
    for line in open(path, encoding="utf-8").read().split("\n"):
        if line.startswith("$ "):
            cur = [line]
            out.append(cur)
        elif cur is not None:
            cur.append(line)
    return out


def trim(seg):
    while seg and seg[-1] == "":
        seg = seg[:-1]
    return seg


def main():
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    if len(args) < 2:
        sys.exit(__doc__)
    page, transcripts = args[0], args[1:]
    pool = [s for t in transcripts for s in steps(t)]
    used, idmap, conflicts, report = set(), {}, [], []
    lines = open(page, encoding="utf-8").read().split("\n")
    result, swapped, i = [], set(), 0
    while i < len(lines):
        if lines[i].strip() != "```text":
            result.append(lines[i])
            i += 1
            continue
        j = i + 1
        while lines[j].strip() != "```":
            j += 1
        block, new_block = lines[i + 1 : j], None
        if any(l.startswith("$ ") for l in block):
            if any(l.strip() == "…" for l in block):
                report.append(f"line {i + 2}: elided, by hand: {block[0][:90]}")
            else:
                first = next(k for k, l in enumerate(block) if l.startswith("$ "))
                new_block, segs = list(block[:first]), []
                for l in block[first:]:
                    if l.startswith("$ "):
                        segs.append([l])
                    else:
                        segs[-1].append(l)
                for seg in segs:
                    fresh = [k for k in range(len(pool)) if k not in used]
                    cands = [k for k in fresh if plain(pool[k][0]) == plain(seg[0])]
                    cands += [k for k in fresh if masked(pool[k][0]) == masked(seg[0]) and k not in cands]
                    if not cands:
                        report.append(f"line {i + 2}: no step for: {seg[0][:110]}")
                        new_block += seg
                        continue
                    used.add(cands[0])
                    new = [shown(l) for l in pool[cands[0]]]
                    if "" not in trim(seg) and "" in new:
                        new = new[: new.index("")]
                    new = [seg[0]] + trim(new)[1:]
                    old_ids, new_ids = HEX.findall("\n".join(trim(seg)[1:])), HEX.findall("\n".join(new[1:]))
                    if len(old_ids) == len(new_ids):
                        for a, b in zip(old_ids, new_ids):
                            if idmap.setdefault(a, b) != b:
                                conflicts.append(f"{a} -> {idmap[a]} and {b} (line {i + 2})")
                    else:
                        report.append(f"line {i + 2}: ids don't pair ({len(old_ids)} vs {len(new_ids)}): {seg[0][:80]}")
                    if "--diff" in sys.argv:
                        d = list(difflib.unified_diff(trim(seg), new, lineterm="", n=0))
                        if d:
                            report.append(f"--- line {i + 2}\n" + "\n".join(d[2:]))
                    new_block += new + [""] * (len(seg) - len(trim(seg)))
                swapped.update(range(len(result) + 1, len(result) + 1 + len(new_block)))
        result += [lines[i]] + (new_block if new_block is not None else block) + [lines[j]]
        i = j + 1

    # The id map applied outside the swapped output: prose, other blocks, and the commands.
    changed = 0
    for n, l in enumerate(result):
        if n in swapped and not l.startswith("$ "):
            continue
        new = HEX.sub(lambda m: idmap.get(m.group(0), m.group(0)), l)
        if new != l:
            changed += 1
            result[n] = new
    print(f"ids mapped: {sum(a != b for a, b in idmap.items())}; lines outside the swaps changed: {changed}")
    for a, b in sorted(idmap.items()):
        if a != b:
            print(f"  {a} -> {b}")
    for c in conflicts:
        print("CONFLICT", c)
    for r in report:
        print(r)
    if "--write" in sys.argv:
        open(page, "w", encoding="utf-8", newline="\n").write("\n".join(result))
        print(f"written: {page}")


if __name__ == "__main__":
    main()
