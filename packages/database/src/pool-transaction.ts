import type pg from 'pg'

/** Own exactly one checked-out connection. Preserve the SQL/work failure even
 * when cleanup fails, and never return a connection in an unknown state. */
export async function withPoolTransaction<T>(
  pool: Pick<pg.Pool, 'connect'>,
  work: (client: pg.PoolClient) => Promise<T>,
): Promise<T> {
  const client = await pool.connect()
  let discard = false
  try {
    await client.query('BEGIN')
    const result = await work(client)
    await client.query('COMMIT')
    return result
  } catch (error) {
    try { await client.query('ROLLBACK') }
    catch { discard = true }
    throw error
  } finally {
    if (discard) client.release(true)
    else client.release()
  }
}
