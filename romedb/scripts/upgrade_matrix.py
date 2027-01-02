"""Previous-version upgrade/restore checks for a release candidate.

One table drives both bundle qualification (check-v2-bundle.py) and the dry run
before tagging (check-upgrades.py). A check applies to every candidate at or
after its first version, so a new release only adds a row for its predecessor.
"""
from dataclasses import dataclass
from pathlib import Path


def parse(version):
    parts = version.split(".")
    assert len(parts) == 3 and all(p.isdigit() for p in parts), f"not a release version: {version}"
    return tuple(int(p) for p in parts)


def at_least(version, first):
    return parse(version) >= parse(first)


@dataclass(frozen=True)
class Upgrade:
    label: str
    previous: str
    script: str
    first: str
    per_node: bool = True


# RomeDB 0.2.9 is the first release under the RomeDB name and the __romedb_
# storage prefix. FastDB 1.x and 2.x databases are not upgradeable, so no
# earlier package applies. Add a row for each RomeDB predecessor from 0.2.10 on,
# using check-v251-upgrade.cjs (the generic previous-package -> candidate check).
UPGRADES = [
    Upgrade("v029", "0.2.9", "check-v251-upgrade.cjs", "0.2.10"),
    Upgrade("v0210", "0.2.10", "check-v251-upgrade.cjs", "0.2.11"),
    Upgrade("v0211", "0.2.11", "check-v251-upgrade.cjs", "0.2.12"),
    Upgrade("v0213", "0.2.13", "check-v251-upgrade.cjs", "0.2.14"),
    Upgrade("v0214", "0.2.14", "check-v251-upgrade.cjs", "0.2.15"),
    Upgrade("v0215", "0.2.15", "check-v251-upgrade.cjs", "0.2.16"),
    Upgrade("v0216", "0.2.16", "check-v251-upgrade.cjs", "0.2.17"),
    Upgrade("v0217", "0.2.17", "check-v251-upgrade.cjs", "0.2.18"),
    Upgrade("v0218", "0.2.18", "check-v251-upgrade.cjs", "0.2.19"),
    Upgrade("v0219", "0.2.19", "check-v251-upgrade.cjs", "0.2.20"),
    Upgrade("v0220", "0.2.20", "check-v251-upgrade.cjs", "0.2.21"),
    Upgrade("v0221", "0.2.21", "check-v251-upgrade.cjs", "0.2.22"),
    Upgrade("v0222", "0.2.22", "check-v251-upgrade.cjs", "0.2.23"),
    Upgrade("v0223", "0.2.23", "check-v251-upgrade.cjs", "0.2.24"),
    Upgrade("v0224", "0.2.24", "check-v251-upgrade.cjs", "0.2.25"),
    Upgrade("v0225", "0.2.25", "check-v251-upgrade.cjs", "0.2.26"),
    Upgrade("v0226", "0.2.26", "check-v251-upgrade.cjs", "0.2.27"),
    Upgrade("v0227", "0.2.27", "check-v251-upgrade.cjs", "0.2.28"),
    Upgrade("v0228", "0.2.28", "check-v251-upgrade.cjs", "0.2.29"),
    Upgrade("v0229", "0.2.29", "check-v251-upgrade.cjs", "0.2.30"),
    Upgrade("v0230", "0.2.30", "check-v251-upgrade.cjs", "0.2.31"),
    Upgrade("v0231", "0.2.31", "check-v251-upgrade.cjs", "0.2.32"),
    Upgrade("v0232", "0.2.32", "check-v251-upgrade.cjs", "0.2.33"),
    Upgrade("v0233", "0.2.33", "check-v251-upgrade.cjs", "0.2.34"),
    Upgrade("v0234", "0.2.34", "check-v251-upgrade.cjs", "0.2.35"),
    Upgrade("v0235", "0.2.35", "check-v251-upgrade.cjs", "0.2.36"),
    Upgrade("v0236", "0.2.36", "check-v251-upgrade.cjs", "0.2.37"),
    Upgrade("v0237", "0.2.37", "check-v251-upgrade.cjs", "0.2.38"),
    Upgrade("v0238", "0.2.38", "check-v251-upgrade.cjs", "0.2.39"),
    Upgrade("v0239", "0.2.39", "check-v251-upgrade.cjs", "0.2.40"),
    Upgrade("v0240", "0.2.40", "check-v251-upgrade.cjs", "0.2.41"),
    Upgrade("v0241", "0.2.41", "check-v251-upgrade.cjs", "0.2.42"),
    Upgrade("v0242", "0.2.42", "check-v251-upgrade.cjs", "0.2.43"),
    Upgrade("v0243", "0.2.43", "check-v251-upgrade.cjs", "0.2.44"),
    Upgrade("v0244", "0.2.44", "check-v251-upgrade.cjs", "0.2.45"),
    Upgrade("v0245", "0.2.45", "check-v251-upgrade.cjs", "0.2.46"),
    Upgrade("v0246", "0.2.46", "check-v251-upgrade.cjs", "0.2.47"),
    Upgrade("v0247", "0.2.47", "check-v251-upgrade.cjs", "0.2.48"),
    Upgrade("v0248", "0.2.48", "check-v251-upgrade.cjs", "0.2.49"),
    Upgrade("v0249", "0.2.49", "check-v251-upgrade.cjs", "0.2.50"),
    Upgrade("v0250", "0.2.50", "check-v251-upgrade.cjs", "0.2.51"),
]

# 0.2.13 changed the stored value prefix from FDB to RDB and does not open files
# from 0.2.12 or earlier, so no package before a break applies to a candidate
# at or after it.
FORMAT_BREAKS = ["0.2.13"]


def applicable(candidate):
    breaks = [b for b in FORMAT_BREAKS if at_least(candidate, b)]
    floor = max(breaks, key=parse) if breaks else "0.0.0"
    return [
        u
        for u in UPGRADES
        if at_least(candidate, u.first)
        and parse(u.previous) < parse(candidate)
        and at_least(u.previous, floor)
    ]


def previous_packages(values, candidate):
    """Parse repeated VERSION=PATH options and require every applicable package."""
    import json
    packages = {}
    for value in values or []:
        version, separator, path = value.partition("=")
        assert separator, f"expected VERSION=PATH, got {value}"
        resolved = Path(path).resolve()
        found = json.loads((resolved / "package.json").read_text())["version"]
        assert found == version, f"{resolved} is {found}, not {version}"
        packages[version] = resolved
    missing = sorted({u.previous for u in applicable(candidate)} - packages.keys(), key=parse)
    assert not missing, f"{candidate} requires previous Node packages: {', '.join(missing)}"
    return packages


def evidence_name(upgrade, index):
    if not upgrade.per_node:
        return "upgrade-fixture", f"{upgrade.label}-upgrade-restore"
    return f"{upgrade.label}-upgrade-fixture-{index}", f"{upgrade.label}-upgrade-restore-{index}"


def run_upgrades(run, root, candidate, candidate_package, packages, nodes, evidence, before_node=None):
    """Run every applicable check: single-node ones with the first runtime, the
    others once per runtime. `run(name, command)` executes and logs one group."""
    scripts = Path(root) / "romedb/scripts"
    for upgrade in applicable(candidate):
        if not upgrade.per_node:
            fixture, name = evidence_name(upgrade, 0)
            run(name, [nodes[0], str(scripts / upgrade.script), str(packages[upgrade.previous]),
                       str(candidate_package), str(Path(evidence) / fixture)])
    for index, node in enumerate(nodes):
        if before_node:
            before_node(index, node)
        for upgrade in applicable(candidate):
            if upgrade.per_node:
                fixture, name = evidence_name(upgrade, index)
                run(name, [node, str(scripts / upgrade.script), str(packages[upgrade.previous]),
                           str(candidate_package), str(Path(evidence) / fixture)])
