"""Private Unix-socket receiver for a synthetic reminder trial."""
import argparse
import contextlib
import fcntl
import json
import os
from pathlib import Path
import socket
import sqlite3
import stat


def read_message(stream):
    with stream.makefile("rb") as reader:
        line = reader.readline(1024 * 1024)
        if not line.endswith(b"\n"):
            raise ValueError("incomplete or oversized message")
        return json.loads(line)


def send_message(stream, message):
    stream.sendall(json.dumps(message).encode() + b"\n")


def listen(directory):
    directory.mkdir(mode=0o700, exist_ok=True)
    if not stat.S_ISDIR(directory.lstat().st_mode) or directory.stat().st_mode & 0o077:
        raise SystemExit("use a private receiver directory (mode 0700)")
    address = directory / "receiver.sock"
    with (directory / "receiver.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        if address.is_socket():
            address.unlink()
        with socket.socket(socket.AF_UNIX) as server, contextlib.closing(
            sqlite3.connect(directory / "received.sqlite3")
        ) as db:
            db.execute("PRAGMA synchronous=FULL")
            db.execute("""CREATE TABLE IF NOT EXISTS received (
                reminder_id INTEGER, generation INTEGER, notice TEXT NOT NULL,
                PRIMARY KEY(reminder_id, generation))""")
            server.bind(os.fspath(address))
            server.listen()
            while True:
                stream, _ = server.accept()
                with stream:
                    stream.settimeout(3)
                    try:
                        notice = read_message(stream)
                        key = notice["reminder_id"], notice["generation"]
                        with db:
                            added = db.execute(
                                "INSERT OR IGNORE INTO received VALUES (?,?,?)",
                                (*key, json.dumps(notice)),
                            ).rowcount
                        if added:
                            print(json.dumps(notice, ensure_ascii=False), flush=True)
                        send_message(stream, {"reminder_id": key[0], "generation": key[1]})
                    except (ConnectionError, TimeoutError, ValueError, KeyError) as error:
                        print(f"Receiver request failed: {type(error).__name__}", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_subparsers(dest="kind", required=True)
    modes.add_parser("listen").add_argument("directory", type=Path)
    for name in ("snooze", "done"):
        action = modes.add_parser(name)
        action.add_argument("scheduler_socket", type=Path)
        action.add_argument("reminder_id", type=int)
        action.add_argument("generation", type=int)
        if name == "snooze":
            action.add_argument("due_at")
    args = parser.parse_args()
    if args.kind == "listen":
        listen(args.directory)
        return
    request = vars(args).copy()
    address = request.pop("scheduler_socket")
    with socket.socket(socket.AF_UNIX) as stream:
        stream.settimeout(5)
        stream.connect(os.fspath(address))
        send_message(stream, request)
        reply = read_message(stream)
    print(json.dumps(reply))
    if "rejected" in reply:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
