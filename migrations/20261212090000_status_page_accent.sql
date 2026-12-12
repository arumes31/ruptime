-- Accent colour (#rrggbb) of a status page; NULL keeps the default green.
ALTER TABLE status_pages ADD COLUMN accent_color TEXT;
