"""Verify Rust/Python vault compatibility using explicitly generated test fixtures."""
from __future__ import annotations

import argparse
import base64
import hashlib
import json
from pathlib import Path
import sys


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--input", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    fixture = json.loads(args.input.read_text(encoding="utf-8"))
    home = Path(fixture["home"]).resolve()
    if not home.is_relative_to(args.input.resolve().parent) or not home.name.startswith("native-contract-"):
        raise ValueError("Only isolated native test fixtures are accepted")
    sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "server"))
    from backend import database
    database.DB_PATH = fixture["database"]
    from backend import vault_backups, vault_device, vault_recovery
    from backend.auth import hash_password
    from argon2.low_level import Type, hash_secret_raw
    from cryptography.hazmat.primitives import hashes, serialization
    from cryptography.hazmat.primitives.asymmetric import padding
    from cryptography.hazmat.primitives.ciphers.aead import AESGCM
    from cryptography.fernet import Fernet
    import pyrage

    def decode(value: str) -> bytes:
        return base64.urlsafe_b64decode(value + "=" * (-len(value) % 4))

    def encode(value: bytes) -> str:
        return base64.urlsafe_b64encode(value).rstrip(b"=").decode("ascii")

    profile = fixture["profile"]
    dek = decode(fixture["data_key"])
    key = hash_secret_raw(b"native-test-master", decode(profile["kdf_salt"]),
                          time_cost=profile["kdf_iterations"], memory_cost=profile["kdf_memory_kib"],
                          parallelism=profile["kdf_parallelism"], hash_len=32, type=Type.ID)
    assert AESGCM(key).decrypt(decode(profile["wrapped_dek_nonce"]), decode(profile["wrapped_dek"]), b"dba-vault:profile:1:v1") == dek
    assert vault_recovery.decrypt_recovery_envelope(profile["recovery_wrapped_dek"]) == dek
    assert hashlib.sha256(vault_backups.canonical(fixture["snapshot"])).hexdigest() == fixture["digest"]
    path = Path(fixture["backup_path"])
    stat = path.stat()
    assert f"{stat.st_dev}:{stat.st_ino}:{stat.st_birthtime_ns}" == fixture["file_id"]
    identity = vault_backups.read_identity(1, fixture["backup_key"]["recipient"])
    document = json.loads(pyrage.decrypt(path.read_bytes(), identities=[pyrage.x25519.Identity.from_str(identity)]))
    assert document["format"] == "dba-vault-backup-v3" and len(document["items"]) == 1
    wrapped = vault_recovery.wrap_dek_for_master_password(dek, "python-test-master", 1)
    new_profile = {**profile, **wrapped}
    wrapping_key = hash_secret_raw(b"python-test-master", decode(new_profile["kdf_salt"]),
                                   time_cost=new_profile["kdf_iterations"], memory_cost=new_profile["kdf_memory_kib"],
                                   parallelism=new_profile["kdf_parallelism"], hash_len=32, type=Type.ID)
    public = serialization.load_pem_public_key((Path(fixture["root"]) / ".vault_recovery_public.pem").read_bytes())
    recovery = public.encrypt(dek, padding.OAEP(mgf=padding.MGF1(hashes.SHA256()), algorithm=hashes.SHA256(), label=b"dba-vault-recovery-v1"))
    legacy_key = Fernet.generate_key()
    legacy_token = Fernet(legacy_key).encrypt(b"python-test-secret")
    # The following Rust test reads and deletes this isolated test credential.
    vault_device.save_key(1, new_profile["wrapped_dek"], wrapping_key)
    result = {"database": fixture["database"], "root": fixture["root"], "profile": new_profile,
              "data_key": encode(dek), "recovery_envelope": encode(recovery), "answer_hash": hash_password("python-answer"),
              "fernet_key": legacy_key.decode(), "fernet_token": legacy_token.decode()}
    args.output.write_text(json.dumps(result, ensure_ascii=False, indent=2), encoding="utf-8")
    print("Python verified native Argon2id, AES-GCM, RSA-OAEP, age, DPAPI, canonical JSON and file identities")


if __name__ == "__main__":
    main()
