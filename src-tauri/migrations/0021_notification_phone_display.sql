-- Keep the bound phone encrypted locally so settings can display it after reopening.
ALTER TABLE notification_settings ADD COLUMN phone_dpapi TEXT NOT NULL DEFAULT '';
