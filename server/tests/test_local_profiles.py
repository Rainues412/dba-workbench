"""A legacy login becomes a local profile without changing encrypted data."""
import sqlite3

import pytest
from cryptography.hazmat.primitives.ciphers.aead import AESGCM

from backend import admin, auth
from backend.migrations import migrate
from test_vault import MASTER_PASSWORD, desktop_unlock, encrypted_item, initialize_vault, unb64


def test_upgrade_preserves_vault_and_retires_old_credentials(client, isolated_app, monkeypatch):
    _, path = isolated_app
    dek, _ = initialize_vault(client)
    item = client.post("/api/vault/items", json=encrypted_item(
        dek, "test-item-key-0001", bytes(range(12)), "preserved-value",
    )).json()
    with sqlite3.connect(path) as conn:
        conn.execute("UPDATE users SET display_name = 'Rain', bio = '保留资料' WHERE id = 1")
        # Reproduce the previous schema version; version 17 changes only data.
        conn.execute("DELETE FROM schema_migrations WHERE version = 17")
        conn.execute("PRAGMA user_version = 16")
        previous_profile = conn.execute("SELECT * FROM vault_profiles").fetchone()
        previous_item = conn.execute("SELECT * FROM vault_items").fetchone()
    migrate(path)
    migrate(path)
    with sqlite3.connect(path) as conn:
        assert conn.execute("SELECT id,username,password_hash,display_name,bio FROM users").fetchone() == (1, "local-1", "!", "Rain", "保留资料")
        assert conn.execute("SELECT * FROM vault_profiles").fetchone() == previous_profile
        assert conn.execute("SELECT * FROM vault_items").fetchone() == previous_item
        assert conn.execute("SELECT COUNT(*) FROM sessions").fetchone() == (0,)
        assert conn.execute("PRAGMA foreign_key_check").fetchall() == []
    with sqlite3.connect(path.with_name(path.stem + ".before-local-profiles.db")) as backup:
        assert backup.execute("SELECT username FROM users").fetchone() == ("test-owner",)
        assert backup.execute("SELECT * FROM vault_items").fetchone() == previous_item
    assert client.get("/api/dashboard/stats").status_code == 401
    monkeypatch.setattr(auth, "_desktop_token", "test-only-upgraded-profile")
    assert client.post("/api/auth/desktop", headers={"X-DBA-Desktop-Token": "test-only-upgraded-profile"}).status_code == 204
    session = client.get("/api/auth/status").json()
    assert session["user"] == {"id": 1, "roles": ["owner"]}
    client.headers["X-CSRF-Token"] = session["csrf_token"]
    assert client.get("/api/auth/profile").json()["display_name"] == "Rain"
    unlock = desktop_unlock(client, MASTER_PASSWORD)
    assert unlock.status_code == 200
    entries = client.get("/api/vault/items", headers={"X-DBA-Vault-Token": unlock.json()["token"]}).json()
    assert entries["items"][0]["ciphertext"] == item["ciphertext"]
    assert b"preserved-value" in AESGCM(dek).decrypt(unb64(item["nonce"]), unb64(item["ciphertext"]), item["aad"].encode())
    monkeypatch.setattr(admin, "_prompt_new_master_password", lambda: "test-only-new-master")
    admin.recover_vault()


def test_offline_recovery_requires_explicit_selection_for_multiple_vaults(client, monkeypatch):
    initialize_vault(client)
    from backend.database import get_db_ctx
    with get_db_ctx() as conn:
        conn.execute("INSERT INTO users(id, username, password_hash) VALUES (2, 'local-2', '!')")
        columns = [row[1] for row in conn.execute("PRAGMA table_info(vault_profiles)") if row[1] != "user_id"]
        names = ",".join(columns)
        conn.execute(f"INSERT INTO vault_profiles(user_id,{names}) SELECT 2,{names} FROM vault_profiles WHERE user_id=1")
        conn.commit()
    monkeypatch.setattr(admin, "_prompt_new_master_password", lambda: pytest.fail("Do not prompt until the profile is selected"))
    with pytest.raises(SystemExit, match="--profile-id"):
        admin.recover_vault()
