-- Test unsaved credentials without replacing the live notification configuration.
-- draft_config contains only an encrypted secret and is erased on save, test failure or expiry.
ALTER TABLE notification_deliveries ADD COLUMN draft_test INTEGER NOT NULL DEFAULT 0 CHECK (draft_test IN (0, 1));
ALTER TABLE notification_deliveries ADD COLUMN draft_config TEXT NOT NULL DEFAULT '';
