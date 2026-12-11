-- Per status page: show a language picker for visitors (off by default).
ALTER TABLE status_pages ADD COLUMN show_language_switcher BOOLEAN NOT NULL DEFAULT FALSE;
