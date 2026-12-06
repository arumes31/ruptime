-- Globalping HTTP monitors saved before the "Check for" select existed: set it from the stored values,
-- so the form keeps showing their keyword / JSON query fields (upstream's form infers it the same way).
UPDATE monitors
SET config = config || jsonb_build_object('responsecheck',
    CASE WHEN COALESCE(config->>'keyword', '') <> '' THEN 'keyword' ELSE 'json-query' END)
WHERE type = 'globalping'
  AND config->>'subtype' = 'http'
  AND COALESCE(config->>'responsecheck', '') = ''
  AND (COALESCE(config->>'keyword', '') <> '' OR COALESCE(config->>'jsonPath', '') <> '');
