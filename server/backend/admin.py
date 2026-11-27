"""Offline-only emergency administration for the local DBA workbench."""
from __future__ import annotations

import argparse
import getpass
import shutil
from pathlib import Path

from backend import database
from backend.database import get_db_ctx, run_startup_migrations
from backend.observability import record_audit
from backend.vault_recovery import (
    MAX_VAULT_MASTER_PASSWORD_LENGTH,
    MIN_VAULT_MASTER_PASSWORD_LENGTH,
    decrypt_recovery_envelope,
    ensure_recovery_key,
    wrap_dek_for_master_password,
)


def _prompt_new_master_password() -> str:
    first = getpass.getpass("New vault master password: ")
    second = getpass.getpass("Confirm new vault master password: ")
    if first != second:
        raise SystemExit("Values do not match")
    if not MIN_VAULT_MASTER_PASSWORD_LENGTH <= len(first) <= MAX_VAULT_MASTER_PASSWORD_LENGTH:
        raise SystemExit(
            f"Vault master password must contain {MIN_VAULT_MASTER_PASSWORD_LENGTH}"
            f" to {MAX_VAULT_MASTER_PASSWORD_LENGTH} characters"
        )
    return first


def recover_vault(username: str | None = None, *, profile_id: int | None = None) -> None:
    with get_db_ctx() as conn:
        rows = conn.execute(
            """SELECT users.id AS user_id, vault_profiles.* FROM users
               JOIN vault_profiles ON vault_profiles.user_id = users.id
               WHERE users.is_active = 1
                 AND (? IS NULL OR users.username = ? COLLATE NOCASE)
                 AND (? IS NULL OR users.id = ?)""",
            (username, username, profile_id, profile_id),
        ).fetchall()
        if not rows:
            raise SystemExit("Vault profile not found")
        if len(rows) != 1:
            raise SystemExit("Multiple local vault profiles; specify --profile-id to select one")
        row = rows[0]
        master_password = _prompt_new_master_password()
        dek = decrypt_recovery_envelope(row["recovery_wrapped_dek"])
        try:
            wrapped = wrap_dek_for_master_password(
                dek,
                master_password,
                int(row["user_id"]),
                memory_kib=int(row["kdf_memory_kib"]),
                iterations=int(row["kdf_iterations"]),
                parallelism=int(row["kdf_parallelism"]),
            )
        except ValueError as exc:
            raise SystemExit("Recovery envelope is invalid") from exc
        conn.execute(
            """UPDATE vault_profiles SET kdf_salt = ?, kdf_memory_kib = ?,
                   kdf_iterations = ?, kdf_parallelism = ?, wrapped_dek = ?,
                   wrapped_dek_nonce = ?, recovery_confirmed_at = NULL,
                   updated_at = CURRENT_TIMESTAMP WHERE user_id = ?""",
            (
                wrapped["kdf_salt"], wrapped["kdf_memory_kib"],
                wrapped["kdf_iterations"], wrapped["kdf_parallelism"],
                wrapped["wrapped_dek"], wrapped["wrapped_dek_nonce"], row["user_id"],
            ),
        )
        conn.execute("DELETE FROM sessions WHERE user_id = ?", (row["user_id"],))
        conn.commit()
    record_audit(
        action="recover-vault", object_type="vault", object_id=str(row["user_id"]),
        result="success", source="offline-cli", actor="offline-admin",
    )
    print("Vault data key was rewrapped; reopen the workbench and unlock with the new master password.")


def backup_recovery_key(output: Path) -> None:
    if not output.is_absolute():
        raise SystemExit("Recovery backup output must be an absolute path")
    output = output.resolve()
    data_directory = Path(database.DB_PATH).resolve().parent
    if output == data_directory or data_directory in output.parents:
        raise SystemExit("Recovery backup output must be outside the server data directory")
    output.mkdir(parents=True, exist_ok=True)
    private_path, public_path = ensure_recovery_key()
    shutil.copy2(private_path, output / private_path.name)
    shutil.copy2(public_path, output / public_path.name)
    print(f"Recovery key pair copied to {output}")


def verify_recovery_key() -> None:
    with get_db_ctx() as conn:
        rows = conn.execute(
            "SELECT user_id, recovery_wrapped_dek FROM vault_profiles"
        ).fetchall()
    for row in rows:
        if len(decrypt_recovery_envelope(row["recovery_wrapped_dek"])) != 32:
            raise SystemExit(f"Recovery envelope failed for user {row['user_id']}")
    print(f"Recovery key verified for {len(rows)} vault profile(s).")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    subparsers = parser.add_subparsers(dest="command", required=True)
    recover = subparsers.add_parser("recover-vault")
    recover.add_argument("username", nargs="?", help=argparse.SUPPRESS)
    recover.add_argument("--profile-id", type=int, help="Select a local profile when more than one vault exists")
    backup = subparsers.add_parser("backup-recovery-key")
    backup.add_argument("--output", required=True, type=Path)
    subparsers.add_parser("verify-recovery-key")
    args = parser.parse_args()
    run_startup_migrations()
    if args.command == "recover-vault":
        recover_vault(args.username, profile_id=args.profile_id)
    elif args.command == "backup-recovery-key":
        backup_recovery_key(args.output)
    else:
        verify_recovery_key()


if __name__ == "__main__":
    main()
