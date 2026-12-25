#!/usr/bin/env python3
"""Set one record of teamofsilicons.com that belongs to Silicon Connect, preserving the rest of the Namecheap zone.

    python3 deploy/dns.py api.connect A 100.57.137.244                    # dry run: reads, snapshots, prints the plan
    python3 deploy/dns.py api.connect A 100.57.137.244 --apply
    python3 deploy/dns.py connect CNAME x.vercel-dns-017.com --replace --apply   # change a record that is already there

shortcut: reuses the reviewed Namecheap code in ../silicon-write/deploy/dns.py instead of copying it; copy it here if that checkout goes away.
Namecheap replaces the whole zone on every write: never run two DNS writers at once.
"""
import datetime, importlib.util, ipaddress, os, sys, uuid
from collections import Counter
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("write_dns", REPO.parent / "silicon-write/deploy/dns.py")
w = importlib.util.module_from_spec(spec); spec.loader.exec_module(w)
OURS = {"connect", "api.connect"}


def main():
    host, kind, address = sys.argv[1], sys.argv[2], sys.argv[3].lower().rstrip(".")
    assert host in OURS and kind in ("A", "CNAME"), "only Silicon Connect's own records, A or CNAME"
    if kind == "A":
        assert ipaddress.IPv4Address(address).is_global, "a public IPv4 address is needed"
    os.umask(0o077)
    directory = REPO / ".local/production" / f"dns-{datetime.datetime.now(datetime.timezone.utc):%Y%m%dT%H%M%SZ}-{uuid.uuid4().hex[:8]}"
    directory.mkdir(parents=True, mode=0o700)
    client = w.Namecheap()
    before = client.get_zone()
    w.snapshot(directory, "before.json", before)
    same = lambda r: r["Type"] == kind and r["Address"].lower().rstrip(".") == address
    existing = [r for r in before["records"] if w.name(r) == host]
    done = len(existing) == 1 and same(existing[0])
    if existing and not done and "--replace" not in sys.argv:
        raise w.DNSFailure(f"A different record exists for {host}.{w.DOMAIN}; pass --replace to change it. No changes made")
    record = {"Name": host, "Type": kind, "Address": address + ("." if kind == "CNAME" else ""), "TTL": "300", "MXPref": "10"}
    planned = dict(before, records=[r for r in before["records"] if w.name(r) != host] + [record])
    print(f"Snapshot: {directory}\nPreserving {len(before['records']) - len(existing)} other records and EmailType={before['email_type']}")
    for r in existing:
        print(f"{'Keep' if done else 'Remove'} {host}.{w.DOMAIN} {r['Type']} {r['Address']}")
    if not done:
        print(f"Add {host}.{w.DOMAIN} {kind} {address} TTL=300")
    if "--apply" not in sys.argv or done:
        return print("No DNS changes made.")
    if not w.same_zone(before, client.get_zone()):
        raise w.DNSFailure("DNS changed since the snapshot; no update submitted")
    client.set_zone(planned)
    after = client.get_zone()
    w.snapshot(directory, "after.json", after)
    others = lambda zone: Counter(w.record_key(r) for r in zone["records"] if w.name(r) != host)
    mine = [r for r in after["records"] if w.name(r) == host]
    if after["email_type"] != before["email_type"] or others(after) != others(before) or len(mine) != 1 or not same(mine[0]):
        raise w.DNSFailure("VERIFY FAILED: inspect the snapshots before any further write")
    print(f"Verified {len(after['records'])} records: {host} is {kind} {address}, everything else unchanged.")


if __name__ == "__main__":
    try:
        main()
    except w.DNSFailure as error:
        sys.exit(str(error))
