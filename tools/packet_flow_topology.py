"""Guest topology-aware placement for synthetic UDP benchmark processes."""
import json
import os
from pathlib import Path
import sys
import unittest


def read_text(path):
    try:
        return Path(path).read_text().strip()
    except OSError:
        return None


def choose_assignment(available, siblings):
    """Prefer separate reported cores for sender, owner and receiver."""
    if len(available) < 3:
        raise RuntimeError("three logical CPUs required")
    if any(not siblings.get(cpu) for cpu in available):
        return available[:3], "unknown-topology"
    selected = []
    groups = set()
    for cpu in available:
        group = siblings[cpu]
        if group not in groups:
            selected.append(cpu)
            groups.add(group)
        if len(selected) == 3:
            return selected, "distinct-guest-cores"
    selected.extend(cpu for cpu in available if cpu not in selected)
    return selected[:3], "shared-guest-core"


def choose_cpus():
    available = sorted(os.sched_getaffinity(0))
    siblings = {
        cpu: read_text(f"/sys/devices/system/cpu/cpu{cpu}/topology/thread_siblings_list")
        for cpu in available
    }
    cpus, placement = choose_assignment(available, siblings)
    print(json.dumps({"placement": placement, "available": available,
                      "guest_siblings": siblings, "sender": cpus[0],
                      "owner": cpus[1], "receiver": cpus[2]}, sort_keys=True),
          file=sys.stderr)
    return cpus


def snapshot():
    paths = ("/proc/self/cgroup", "/proc/stat", "/sys/fs/cgroup/cpu.max",
             "/sys/fs/cgroup/cpu.stat", "/sys/fs/cgroup/cpuset.cpus.effective")
    print(json.dumps({"allowed_cpus": sorted(os.sched_getaffinity(0)),
                      "guest_observations": {p: read_text(p) for p in paths}},
                     sort_keys=True))


class PlacementTests(unittest.TestCase):
    def test_prefers_distinct_cores(self):
        self.assertEqual(choose_assignment([0, 1, 2, 3, 4, 5],
                         {0: "0-1", 1: "0-1", 2: "2-3", 3: "2-3",
                          4: "4-5", 5: "4-5"}),
                         ([0, 2, 4], "distinct-guest-cores"))

    def test_two_cores_keeps_sender_and_owner_separate(self):
        self.assertEqual(choose_assignment([0, 1, 2, 3],
                         {0: "0-1", 1: "0-1", 2: "2-3", 3: "2-3"}),
                         ([0, 2, 1], "shared-guest-core"))

    def test_unknown_topology_is_labeled(self):
        self.assertEqual(choose_assignment([2, 4, 6], {}),
                         ([2, 4, 6], "unknown-topology"))

    def test_insufficient_cpu_count(self):
        with self.assertRaises(RuntimeError):
            choose_assignment([0, 1], {})


if __name__ == "__main__":
    if sys.argv[1:] == ["--snapshot"]:
        snapshot()
    else:
        unittest.main()
