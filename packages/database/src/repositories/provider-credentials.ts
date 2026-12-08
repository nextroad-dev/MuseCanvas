import type pg from 'pg'
import { withPoolTransaction } from '../pool-transaction'

/**
 * Row access for `provider_credentials`. Ciphertext columns are returned as-is:
 * turning them into a secret is `openStoredCredential` in packages/providers, so
 * this package never depends on key material.
 */
export interface ProviderCredentialRow {
  id: string
  display_name: string
  adapter: string | null
  provider_id: string | null
  schema_id: string | null
  schema_version: number
  base_url: string | null
  enabled: boolean
  payload_encrypted: string | null
  api_key_encrypted: string | null
  api_key_fingerprint: string | null
  encryption_key_id: string | null
  configured_fields: Record<string, unknown> | null
  last_test_status: string | null
  last_test_error_code: string | null
  last_tested_at: Date | null
  test_requested_at: Date | null
  test_requested_by: string | null
  test_claimed_at: Date | null
  created_by: string | null
  updated_by: string | null
  created_at: Date
  updated_at: Date
  deleted_at: Date | null
}

type Queryable = pg.PoolClient | pg.Pool

/** A live (not soft-deleted) credential, or null. Disabled rows are returned; callers decide. */
export async function findProviderCredential(client: Queryable, id: string): Promise<ProviderCredentialRow | null> {
  const result = await client.query<ProviderCredentialRow>(
    'SELECT * FROM provider_credentials WHERE id=$1 AND deleted_at IS NULL',
    [id],
  )
  return result.rows[0] ?? null
}

export type ProviderCredentialTestResult =
  | { status: 'success' }
  | { status: 'failed'; errorCode: string }

/**
 * Opens a connectivity test request: the row reads 'pending' until a worker
 * settles it. Returns the request's identity (its timestamp), or null for a
 * missing or deleted credential. A repeated click simply supersedes the open
 * request; the older probe's result is then discarded on settle.
 */
export async function requestProviderCredentialTest(
  client: Queryable,
  id: string,
  actorId: string | null,
): Promise<Date | null> {
  const result = await client.query<{ test_requested_at: Date }>(
    `UPDATE provider_credentials
        SET last_test_status='pending',last_test_error_code=NULL,
            -- Retain millisecond precision for the JS Date, but make the
            -- identity advance even with rapid supersedes or clock rollback.
            test_requested_at=GREATEST(date_trunc('milliseconds',clock_timestamp()),
              date_trunc('milliseconds',test_requested_at)+interval '1 millisecond',
              date_trunc('milliseconds',last_tested_at)+interval '1 millisecond'),
            test_requested_by=$2,test_claimed_at=NULL
      WHERE id=$1 AND deleted_at IS NULL
      RETURNING test_requested_at`,
    [id, actorId],
  )
  return result.rows[0]?.test_requested_at ?? null
}

export type ClaimedCredentialTest = { id: string; requestedAt: Date; requestedBy: string | null; claimToken: string }

// Preserve the request, claim and version at full SQL precision across pg/JS boundaries.
// A reclaimed worker or changed credential can no longer settle old work.
const claimTokenSql = `jsonb_build_array(extract(epoch FROM test_requested_at),extract(epoch FROM test_claimed_at),extract(epoch FROM updated_at))::text`

/**
 * Claims up to `limit` open requests for this worker. A claim older than
 * `staleAfterMs` is treated as abandoned (its worker died) and claimed again.
 */
export async function claimProviderCredentialTests(
  client: Queryable,
  limit: number,
  staleAfterMs: number,
): Promise<ClaimedCredentialTest[]> {
  const result = await client.query<{ id: string; test_requested_at: Date; test_requested_by: string | null; claim_token: string }>(
    `UPDATE provider_credentials SET test_claimed_at=clock_timestamp()
      WHERE id IN (
        SELECT id FROM provider_credentials
         WHERE test_requested_at IS NOT NULL AND deleted_at IS NULL
           AND (test_claimed_at IS NULL OR test_claimed_at < clock_timestamp() - ($2::int * interval '1 millisecond'))
         ORDER BY test_requested_at
         LIMIT $1
         FOR UPDATE SKIP LOCKED)
      RETURNING id,test_requested_at,test_requested_by,${claimTokenSql} AS claim_token`,
    [limit, staleAfterMs],
  )
  return result.rows.map(row => ({ id: row.id, requestedAt: row.test_requested_at, requestedBy: row.test_requested_by, claimToken: row.claim_token }))
}

/**
 * Stamps an outcome only for the exact request, current claim and unchanged
 * credential. The audit entry commits atomically with the outcome.
 */
export async function recordProviderCredentialTest(
  client: pg.Pool,
  id: string,
  result: ProviderCredentialTestResult,
  options: { actorId?: string | null; requestedAt: Date; claimToken: string },
): Promise<boolean> {
  return withPoolTransaction(client, async conn => {
    const errorCode = result.status === 'failed' ? result.errorCode : null
    const updated = await conn.query(
      `UPDATE provider_credentials
          SET last_test_status=$2,last_test_error_code=$3,last_tested_at=GREATEST(clock_timestamp(),test_requested_at),
              test_requested_at=NULL,test_requested_by=NULL,test_claimed_at=NULL
        WHERE id=$1 AND deleted_at IS NULL AND date_trunc('milliseconds',test_requested_at)=$4::timestamptz
          AND test_claimed_at IS NOT NULL AND ${claimTokenSql}=$5::text`,
      [id, result.status, errorCode, options.requestedAt, options.claimToken],
    )
    if (updated.rowCount === 1) {
      await conn.query(
        'INSERT INTO audit_logs(actor_id,action,target_type,target_id,summary) VALUES($1,$2,$3,$4,$5)',
        [options.actorId ?? null, 'provider_credential.test', 'provider_credential', id,
          errorCode === null ? { status: result.status } : { status: result.status, errorCode }],
      )
    }
    return updated.rowCount === 1
  })
}
