#!/usr/bin/env python3
"""Runs a server against its OWN throwaway PostgreSQL cluster. Used by original.json and port.json alike.

    pg_run.py <command> [args...]      "${PG_URL}" in an argument becomes the cluster's URL

Why: `analyze_db_health` prints the cluster's live statistics (connections, cache hit rates, vacuum
state). In a cluster shared with other ports those depend on who else used it and when, so the original
did not reproduce its own recording. Here every run starts from the same state: initdb into the run's
temp directory ($TMPDIR, which the replay harness makes per run and deletes), a free port on 127.0.0.1,
the same pg_setup.sh, the server, then the cluster is stopped. What still changes between two such
runs of the original is marked unstable by recording it several times (`record --runs N`).

Standard library only. As root, PostgreSQL runs as the OS user `postgres` (it refuses to run as root).
"""

import glob
import os
import pwd
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time

HERE = os.path.dirname(os.path.abspath(__file__))
DATABASE = "replay_pg"
# Throwaway data: no fsync. Autovacuum is off so that its timing cannot touch the statistics mid-run.
SETTINGS = ["fsync=off", "synchronous_commit=off", "full_page_writes=off", "autovacuum=off",
            "max_connections=20", "shared_buffers=32MB", "logging_collector=off"]


def bindir():
    if os.environ.get("PG_BIN"):
        return os.environ["PG_BIN"]
    found = shutil.which("initdb")
    if found:
        return os.path.dirname(found)
    def version(path):
        name = path.split(os.sep)[-2]
        return int(name) if name.isdigit() else -1
    dirs = sorted(glob.glob("/usr/lib/postgresql/*/bin"), key=version)
    if not dirs:
        sys.exit("pg_run.py: no PostgreSQL binaries (set PG_BIN to the directory holding initdb and postgres)")
    return dirs[-1]


def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def accepts(port):
    try:
        socket.create_connection(("127.0.0.1", port), timeout=0.2).close()
        return True
    except OSError:
        return False


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    bins = bindir()
    as_user = {}
    if os.geteuid() == 0:
        account = pwd.getpwnam("postgres")
        as_user = {"user": account.pw_uid, "group": account.pw_gid, "extra_groups": []}
    work = None
    for base in (None, "/tmp"):  # $TMPDIR first; /tmp if the postgres user cannot get into it
        work = tempfile.mkdtemp(prefix="pg-", dir=base)
        if not as_user:
            break
        os.chown(work, account.pw_uid, account.pw_gid)
        # The harness's run directory (<root>/tmp, both 0700 root): let the postgres user pass through
        # to its own directory. Nothing above those two levels is touched.
        parent = os.path.dirname(work)
        for _ in range(2):
            if not os.stat(parent).st_mode & 0o001 and os.stat(parent).st_uid == 0:
                os.chmod(parent, os.stat(parent).st_mode | 0o011)
            parent = os.path.dirname(parent)
        if subprocess.run(["test", "-w", work], **as_user).returncode == 0:
            break
        shutil.rmtree(work, ignore_errors=True)
        work = None
    if work is None:
        sys.exit("pg_run.py: no temporary directory the postgres user can write to")
    data = os.path.join(work, "data")
    env = {"PATH": bins + os.pathsep + os.environ.get("PATH", ""), "LC_ALL": "C", "TZ": "UTC", "HOME": work}
    log = open(os.path.join(work, "log"), "wb")
    if as_user:
        os.chown(log.name, as_user["user"], as_user["group"])

    postgres = port = server = None

    def fail(message):
        log.flush()
        with open(log.name, "rb") as fh:
            sys.stderr.buffer.write(fh.read()[-4000:])
        if postgres is None:
            shutil.rmtree(work, ignore_errors=True)
        sys.exit("pg_run.py: " + message)

    made = subprocess.run([os.path.join(bins, "initdb"), "-D", data, "-A", "trust", "-U", "postgres",
                           "--locale=C", "--encoding=UTF8", "--no-sync"],
                          stdout=log, stderr=log, stdin=subprocess.DEVNULL, env=env, cwd=work, **as_user)
    if made.returncode:
        fail("initdb failed")

    for _ in range(5):  # another process may take the port between the probe and the bind
        port = free_port()
        options = ["-p", str(port), "-c", "listen_addresses=127.0.0.1", "-c", "unix_socket_directories="]
        for setting in SETTINGS:
            options += ["-c", setting]
        # Same process group as this script, so the harness's killpg reaches it if we are killed.
        postgres = subprocess.Popen([os.path.join(bins, "postgres"), "-D", data, *options],
                                    stdout=log, stderr=log, stdin=subprocess.DEVNULL, env=env, cwd=work, **as_user)
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline and postgres.poll() is None and not accepts(port):
            time.sleep(0.05)
        if postgres.poll() is None and accepts(port):
            break
        postgres.kill()
        postgres.wait()
        postgres = None
    if postgres is None:
        fail("postgres did not start")

    def stop(*_):
        if server is not None and server.poll() is None:
            server.terminate()
            try:
                server.wait(2)
            except subprocess.TimeoutExpired:
                server.kill()
        if postgres.poll() is None:
            postgres.send_signal(signal.SIGQUIT)  # immediate shutdown; the data is thrown away
            try:
                postgres.wait(5)
            except subprocess.TimeoutExpired:
                postgres.kill()
        shutil.rmtree(work, ignore_errors=True)

    def on_signal(number, _frame):
        stop()
        sys.exit(128 + number)

    signal.signal(signal.SIGTERM, on_signal)
    signal.signal(signal.SIGINT, on_signal)
    signal.signal(signal.SIGHUP, on_signal)
    try:
        setup = subprocess.run(["sh", os.path.join(HERE, "pg_setup.sh"), str(port)], stdout=log, stderr=log,
                               stdin=subprocess.DEVNULL, env={**os.environ, "PATH": env["PATH"]})
        if setup.returncode:
            fail("pg_setup.sh failed")
        url = f"postgresql://postgres@127.0.0.1:{port}/{DATABASE}"
        command = [arg.replace("${PG_URL}", url) for arg in sys.argv[1:]]
        server = subprocess.Popen(command)  # stdin, stdout, stderr and the working directory are the harness's
        code = server.wait()
    finally:
        stop()
    sys.exit(code if code >= 0 else 128 - code)


if __name__ == "__main__":
    main()
