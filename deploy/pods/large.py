#!/usr/bin/env python3
"""For large-move.sh: fills /data/connect.sqlite with made-up records, encrypted with the key it is given, as the server does."""
import base64
import ctypes
import ctypes.util
import json
import os
import sqlite3
import sys

crypto = ctypes.CDLL(ctypes.util.find_library("crypto") or "libcrypto.so.3")
crypto.EVP_CIPHER_CTX_new.restype = crypto.EVP_aes_256_gcm.restype = ctypes.c_void_p
KEY = bytes.fromhex(sys.argv[1])
CONTEXT, AES = ctypes.c_void_p(crypto.EVP_CIPHER_CTX_new()), ctypes.c_void_p(crypto.EVP_aes_256_gcm())
FILE = "/data/connect.sqlite"


def encrypt(plain, bound_to):
    nonce, size = os.urandom(12), ctypes.c_int()
    sealed, tag = ctypes.create_string_buffer(len(plain)), ctypes.create_string_buffer(16)
    for ok in (crypto.EVP_EncryptInit_ex(CONTEXT, AES, None, KEY, nonce),
               crypto.EVP_EncryptUpdate(CONTEXT, None, ctypes.byref(size), bound_to, len(bound_to)),
               crypto.EVP_EncryptUpdate(CONTEXT, sealed, ctypes.byref(size), plain, len(plain)),
               crypto.EVP_EncryptFinal_ex(CONTEXT, ctypes.create_string_buffer(16), ctypes.byref(size)),
               crypto.EVP_CIPHER_CTX_ctrl(CONTEXT, 16, 16, tag)):  # 16: EVP_CTRL_GCM_GET_TAG
        assert ok == 1
    return base64.b64encode(nonce + sealed.raw + tag.raw).decode()


db = sqlite3.connect(FILE)
for n, size in enumerate([20_000_000] * 8 + [1_500] * 60_000):
    row = ["large", f"large{n:07}", "production", "somebody", "somebody"]
    value = encrypt(json.dumps({"id": row[1], "more": "x" * size}).encode(), json.dumps(row, separators=(",", ":")).encode())
    db.execute("INSERT INTO records(kind,id,environment,org_id,owner_id,value) VALUES(?,?,?,?,?,?)", [*row, value])
db.commit()
db.close()
for name in os.listdir("/data"):
    os.chown(f"/data/{name}", 65532, 65532)
print(f"The old database has {os.path.getsize(FILE) // 1_000_000} MB.")
