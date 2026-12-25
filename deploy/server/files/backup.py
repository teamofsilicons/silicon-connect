"""Copy the running service's database, check the copy, and store it in the stack's bucket."""
import datetime, gzip, os, shutil, sqlite3, subprocess, sys, tempfile

source = sys.argv[1] if len(sys.argv) > 1 else "/var/lib/silicon-connect/connect.sqlite"
bucket = open("/etc/silicon-connect/bucket").read().strip()
with tempfile.TemporaryDirectory() as work:
    copy = os.path.join(work, "connect.sqlite")
    live, saved = sqlite3.connect(f"file:{source}?mode=ro", uri=True), sqlite3.connect(copy)
    live.backup(saved)
    assert saved.execute("PRAGMA integrity_check").fetchone() == ("ok",), "the copy is damaged"
    records = saved.execute("SELECT count(*) FROM records").fetchone()[0]
    assert records, "the copy has no records"
    saved.close()
    with open(copy, "rb") as plain, gzip.open(copy + ".gz", "wb") as packed:
        shutil.copyfileobj(plain, packed)
    key = f"backups/{datetime.datetime.now(datetime.timezone.utc):%Y-%m-%dT%H%M%SZ}.sqlite.gz"
    subprocess.run(["aws", "s3", "cp", "--only-show-errors", copy + ".gz", f"s3://{bucket}/{key}"], check=True)
print(f"saved {records} records as {key}")
