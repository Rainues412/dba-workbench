-- Keep stable IDs: vault AAD, encrypted data and backups refer to these IDs.
-- Retire login credentials without deleting any profile or dependent data.
-- Vacate the unique username namespace before assigning internal identities.
UPDATE users SET username = 'migration-' || hex(randomblob(32));
UPDATE users SET username = 'local-' || id, password_hash = '!';
DELETE FROM sessions;
DELETE FROM login_attempts;
