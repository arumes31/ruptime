-- "Allow changes" moved from the API to the MCP settings: keep an existing choice under its new key.
INSERT INTO settings (key, value)
SELECT 'mcpWriteEnabled', value FROM settings WHERE key = 'apiWriteEnabled'
ON CONFLICT (key) DO NOTHING;
DELETE FROM settings WHERE key = 'apiWriteEnabled';
