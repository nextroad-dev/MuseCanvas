-- Forward migration (v21):
-- Multi-provider third-party web fetch configurations (Firecrawl, Jina, Tavily, Exa, Zhipu,
-- UniFuncs, Spider, Olostep, Parallel, Cloudflare Browser Rendering, Crawl4AI).
-- API keys and tokens are NEVER stored in SQLite; only `credential_ref` pointing into
-- `CredentialStore` is persisted here.

CREATE TABLE fetch_providers (
  id               TEXT PRIMARY KEY,
  kind             TEXT NOT NULL CHECK (
                     kind IN (
                       'firecrawl',
                       'jina',
                       'tavily',
                       'exa',
                       'zhipu',
                       'unifuncs',
                       'spider',
                       'olostep',
                       'parallel',
                       'cloudflare',
                       'crawl4ai'
                     )
                   ),
  name             TEXT NOT NULL,
  base_url         TEXT,
  account_id       TEXT,
  auth_optional    INTEGER NOT NULL DEFAULT 0,
  revision         INTEGER NOT NULL DEFAULT 1,
  credential_ref   TEXT NOT NULL,
  last_test_at     INTEGER,
  last_test_status TEXT CHECK (
                     last_test_status IS NULL
                     OR last_test_status IN ('ok', 'authFailed', 'rateLimited', 'error')
                   ),
  last_test_error  TEXT,
  created_at       INTEGER NOT NULL,
  updated_at       INTEGER NOT NULL
);
