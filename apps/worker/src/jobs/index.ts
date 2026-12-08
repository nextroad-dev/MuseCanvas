import type pg from 'pg'
import { assertProviderLease, fenceProviderContext, providerLeaseSignal, ProviderLeaseLostError, updateProviderRunState, withProviderLease } from './lease'

import { createHash } from 'node:crypto'
import { RUNTIME_SETTINGS_DEFAULTS } from '@musecanvas/contracts'
import {
  acquireModelCapacity,
  appendMediaJobCompleted,
  db,
  getLatestModelConfigRevision,
  getLatestProviderRunForJob,
  getModelConfigRevisionById,
  getProviderRunById,
  registerOutputIngestion,
  transaction,
  updateOutputIngestion,
  getOutputIngestionByRunIndex,
  findProviderCredential,
  type ModelConfigRevisionEntity,
  type ProviderRunEntity,
} from '@musecanvas/database'
import {
  decodeStoredCredential,
  decryptStoredCredential,
  hasStoredCredentialSecret,
  type MediaInputImage,
  type MediaProviderPlugin,
  type MediaRequest,
  type OperationResult,
  type OutputDescriptor,
  type ProviderConfig,
  LanguageModelHttpError,
  NormalizedProviderError,
  buildDerivedPreview,
  type DerivedPreview,
} from '@musecanvas/providers'
import { createMediaExecutionContext, resolveMediaPlugin } from '../plugins/availability'
import { decideCapacityDenial, decideClaimedJob, decideJobClaim, decideSubmitResult } from './process-job-decisions'
import { LifecyclePersistenceError, MAX_PRE_RUN_ATTEMPTS, reconcileCancellation, reconcileUnknownSubmission, unknownSubmissionExpired } from './lifecycle'
import {
  inspectInputImage,
  MAX_INPUT_IMAGES,
  MAX_UPLOAD_IMAGE_BYTES,
  MAX_UPLOAD_TOTAL_BYTES,
} from '@musecanvas/providers/core/image-input'
import type { InputLimits } from '@musecanvas/providers/core/image-input'
import { preprocessPrompt, type PreprocessPromptJob } from '../preprocessing'
import { getStorageDriver, putStorageObjectLarge, storageOperationSignal, type WorkerStorageDriver } from '../shared/storage'
import { resolveMaxOutputBytes as resolveRuntimeMaxOutputBytes, resolveProviderTimeoutMs, resolveRuntimeSettings } from '../shared/runtime'
import {
  PROVIDER_RUN_STATE_KEY_ID,
  SyncRetryPersistenceError,
  decryptOpaqueState,
  encryptOpaqueState,
  ingestionStorageKey,
  isCancelRequested,
  isNonTerminalRunState,
  isSyncRetryPersistenceError,
  isSyncRetryableResultError,
  nextActionAtForRetryAfter,
  planSyncSubmitRetry,
  redactForLog,
  resolveOutputMaxBytes,
  shouldCreateNewRun,
  stripOutputManifest,
  submissionUnknownNextActionAt,
  syncNoRemotePollCode,
} from '../provider-state'

/** Keep the GET deadline alive while consuming the S3 body after headers. */
export async function readInputBody(body: AsyncIterable<Uint8Array> & { destroy?: (error?: Error) => void }, signal: AbortSignal, maxBytes: number): Promise<Buffer> {
  let abort: () => void = () => {}
  const canceled = new Promise<never>((_, reject) => {
    abort = () => {
      try { body.destroy?.(signal.reason instanceof Error ? signal.reason : undefined) } finally { reject(signal.reason || new Error('STORAGE_OPERATION_TIMEOUT')) }
    }
    if (signal.aborted) abort()
    else signal.addEventListener('abort', abort, { once: true })
  })
  try {
    const reading = (async () => {
      const chunks: Buffer[] = []
      let total = 0
      for await (const chunk of body) {
        signal.throwIfAborted()
        total += chunk.byteLength
        if (total > maxBytes) {
          const error = new Error('INVALID_INPUT_IMAGE_SIZE')
          body.destroy?.(error)
          throw error
        }
        chunks.push(Buffer.from(chunk))
      }
      return Buffer.concat(chunks)
    })()
    return await Promise.race([reading, canceled])
  }
  finally { signal.removeEventListener('abort', abort) }
}

async function resolveInputLimits(): Promise<InputLimits> {
  try {
    const runtime = await resolveRuntimeSettings()
    return { maxImageBytes: runtime.maxImageBytes, maxTotalBytes: runtime.maxTotalBytes, maxInputs: runtime.maxInputs }
  } catch {
    return {
      maxImageBytes: RUNTIME_SETTINGS_DEFAULTS.maxImageBytes,
      maxTotalBytes: RUNTIME_SETTINGS_DEFAULTS.maxTotalBytes,
      maxInputs: RUNTIME_SETTINGS_DEFAULTS.maxInputs,
    }
  }
}

export function validateStoredInputImage(
  data: Buffer,
  expected: { mimeType: string; sizeBytes: number; checksum: string },
  limits?: InputLimits,
): { width: number; height: number; mimeType: 'image/png' | 'image/jpeg'; sizeBytes: number } {
  const inspected = inspectInputImage(data, limits)
  if (data.length !== expected.sizeBytes) throw new Error('INVALID_INPUT_IMAGE_SIZE')
  if (inspected.mimeType !== expected.mimeType) throw new Error('INVALID_INPUT_IMAGE')
  const checksum = createHash('sha256').update(data).digest('hex')
  if (!expected.checksum || checksum !== expected.checksum) throw new Error('INVALID_INPUT_IMAGE')
  return inspected
}

export async function loadAndValidateInputImages(
  jobId: string,
): Promise<Array<{ data: Buffer; mimeType: 'image/png' | 'image/jpeg' }> | undefined> {
  const rows = await db().query(
    `SELECT gji.position, gii.id, gii.object_key, gii.mime_type, gii.size_bytes, gii.checksum
     FROM generation_job_inputs gji
     JOIN generation_input_images gii ON gii.id = gji.input_image_id
     WHERE gji.job_id = $1 AND gii.deleted_at IS NULL
     ORDER BY gji.position ASC`,
    [jobId],
  )
  if (!rows.rows.length) return undefined
  const limits = await resolveInputLimits()
  const maxInputs = limits.maxInputs ?? MAX_INPUT_IMAGES
  const maxSingle = limits.maxImageBytes ?? MAX_UPLOAD_IMAGE_BYTES
  const maxTotal = limits.maxTotalBytes ?? MAX_UPLOAD_TOTAL_BYTES
  if (rows.rows.length > maxInputs) {
    throw new Error('INVALID_INPUT_IMAGE')
  }

  let totalBytes = 0
  const inputImages: Array<{ data: Buffer; mimeType: 'image/png' | 'image/jpeg' }> = []

  for (const row of rows.rows) {
    let storage: WorkerStorageDriver
    try {
      storage = await getStorageDriver()
    } catch {
      throw new Error('STORAGE_NOT_CONFIGURED')
    }
    let s3Res
    const inputDeadline = storageOperationSignal()
    try {
      s3Res = await storage.open(row.object_key, inputDeadline)
    } catch {
      throw new Error('INPUT_IMAGE_UNAVAILABLE')
    }
    if (!s3Res.body) {
      throw new Error('INPUT_IMAGE_UNAVAILABLE')
    }

    const contentLength = s3Res.contentLength
    if (contentLength !== undefined) {
      if (contentLength <= 0 || contentLength > maxSingle) {
        throw new Error('INVALID_INPUT_IMAGE_SIZE')
      }
      if (totalBytes + contentLength > maxTotal) {
        throw new Error('INVALID_INPUT_IMAGE_SIZE')
      }
    }

    let data: Buffer
    try {
      data = await readInputBody(s3Res.body, inputDeadline, Math.min(maxSingle, maxTotal - totalBytes))
    } catch (error) {
      if (error instanceof Error && error.message === 'INVALID_INPUT_IMAGE_SIZE') throw error
      throw new Error('INPUT_IMAGE_UNAVAILABLE', { cause: error })
    }

    if (data.length === 0 || data.length > maxSingle) {
      throw new Error('INVALID_INPUT_IMAGE_SIZE')
    }
    totalBytes += data.length
    if (totalBytes > maxTotal) {
      throw new Error('INVALID_INPUT_IMAGE_SIZE')
    }

    const inspected = validateStoredInputImage(data, {
      mimeType: row.mime_type,
      sizeBytes: Number(row.size_bytes),
      checksum: row.checksum,
    }, limits)
    inputImages.push({ data, mimeType: inspected.mimeType })
  }

  return inputImages
}

/** Load all input kinds exactly once, preserving their role and position. */
export async function loadMediaInputRows(jobId: string, database: Pick<pg.Pool, 'query'> = db()): Promise<Array<Record<string, unknown>>> {
  const res = await database.query(
    `SELECT * FROM (
       SELECT gji.position, gji.role, mu.id, mu.object_key, mu.mime_type, mu.size_bytes, mu.checksum, mu.media_kind
       FROM generation_job_inputs gji
       JOIN media_uploads mu ON mu.id = gji.upload_id
       WHERE gji.job_id = $1 AND mu.deleted_at IS NULL
       UNION ALL
       SELECT gji.position, gji.role, a.id, a.object_key, a.mime_type, a.size_bytes, a.checksum, a.media_kind
       FROM generation_job_inputs gji
       JOIN assets a ON a.id = gji.asset_id
       WHERE gji.job_id = $1 AND a.deleted_at IS NULL AND a.media_kind = 'image' AND a.mime_type IN ('image/png','image/jpeg')
       UNION ALL
       SELECT gji.position, gji.role, gii.id, gii.object_key, gii.mime_type, gii.size_bytes, gii.checksum, gii.media_kind
       FROM generation_job_inputs gji
       JOIN generation_input_images gii ON gii.id = gji.input_image_id
       WHERE gji.job_id = $1 AND gji.upload_id IS NULL AND gji.asset_id IS NULL AND gii.deleted_at IS NULL
     ) inputs ORDER BY inputs.position ASC`,
    [jobId],
  )
  const count = await database.query(
    `SELECT count(*)::int AS count FROM generation_job_inputs
     WHERE job_id = $1 AND (upload_id IS NOT NULL OR asset_id IS NOT NULL OR input_image_id IS NOT NULL)`,
    [jobId],
  )
  // Deleted/missing references must fail instead of silently dropping chosen inputs.
  if (Number(count.rows[0]?.count || 0) > res.rows.length) throw new Error('INPUT_IMAGE_UNAVAILABLE')
  return res.rows
}

/** Unified reader, with the legacy reader retained only for older schemas. */
async function resolveMediaInputImages(jobId: string): Promise<MediaInputImage[] | undefined> {
  let rows: Array<Record<string, unknown>>
  try {
    rows = await loadMediaInputRows(jobId)
  } catch (error) {
    const code = (error as { code?: string } | null)?.code
    if (code !== '42P01' && code !== '42703') throw error
    const legacy = await loadAndValidateInputImages(jobId)
    return legacy?.map(item => ({ data: item.data, mimeType: item.mimeType }))
  }
  if (rows.length > 0) {
    const limits = await resolveInputLimits()
    const maxSingle = limits.maxImageBytes ?? MAX_UPLOAD_IMAGE_BYTES
    const maxTotal = limits.maxTotalBytes ?? MAX_UPLOAD_TOTAL_BYTES
    const maxInputs = limits.maxInputs ?? MAX_INPUT_IMAGES
    const imageRows = rows.filter(row => String(row.mime_type || '').startsWith('image/'))
    if (imageRows.length > maxInputs) throw new Error('INVALID_INPUT_IMAGE')
    const images: MediaInputImage[] = []
    let totalBytes = 0
    for (const row of rows) {
      const mime = String(row.mime_type || '')
      if (!mime.startsWith('image/')) continue
      let storage: WorkerStorageDriver
      try {
        storage = await getStorageDriver()
      } catch {
        throw new Error('STORAGE_NOT_CONFIGURED')
      }
      let s3Res
      const inputDeadline = storageOperationSignal()
      try {
        s3Res = await storage.open(String(row.object_key), inputDeadline)
      } catch {
        throw new Error('INPUT_IMAGE_UNAVAILABLE')
      }
      if (!s3Res.body) throw new Error('INPUT_IMAGE_UNAVAILABLE')
      if (s3Res.contentLength !== undefined && (
        s3Res.contentLength <= 0 ||
        s3Res.contentLength > maxSingle ||
        totalBytes + s3Res.contentLength > maxTotal
      )) throw new Error('INVALID_INPUT_IMAGE_SIZE')
      let data: Buffer
      try {
        data = await readInputBody(s3Res.body, inputDeadline, Math.min(maxSingle, maxTotal - totalBytes))
      } catch (error) {
        if (error instanceof Error && error.message === 'INVALID_INPUT_IMAGE_SIZE') throw error
        throw new Error('INPUT_IMAGE_UNAVAILABLE', { cause: error })
      }
      if (data.length === 0 || data.length > maxSingle) throw new Error('INVALID_INPUT_IMAGE_SIZE')
      totalBytes += data.length
      if (totalBytes > maxTotal) throw new Error('INVALID_INPUT_IMAGE_SIZE')
      const expected = { mimeType: mime, sizeBytes: Number(row.size_bytes), checksum: String(row.checksum || '') }
      try {
        validateStoredInputImage(data, expected, limits)
      } catch {
        throw new Error('INVALID_INPUT_IMAGE')
      }
      const inspected = inspectInputImage(data, limits)
      images.push({ data, mimeType: inspected.mimeType, width: inspected.width, height: inspected.height, sizeBytes: data.length, role: (row.role as string) || undefined })
    }
    return images.length > 0 ? images : undefined
  }
  return undefined
}

export interface PersistJobSuccessInput {
  jobId: string
  createdBy: string
  prompt: string
  uploaded: Array<{
    key: string
    image: { mimeType: string; width?: number | null; height?: number | null; data?: Buffer; durationSeconds?: number | null; fps?: number | null; metadata?: Record<string, unknown> | null }
    checksum: string
    mediaKind?: 'image' | 'video'
    sizeBytes?: number
  }>
}

export async function persistJobSuccess(
  client: pg.PoolClient,
  input: PersistJobSuccessInput,
): Promise<boolean> {
  const current = await client.query(
    'SELECT status,deleted_at,cancel_requested_at FROM generation_jobs WHERE id=$1 FOR UPDATE',
    [input.jobId],
  )
  if (
    !current.rows[0] ||
    current.rows[0].deleted_at ||
    current.rows[0].cancel_requested_at ||
    current.rows[0].status === 'canceled' ||
    current.rows[0].status !== 'running'
  ) {
    return false
  }
  await client.query("UPDATE generation_jobs SET phase='asset_persisting',updated_at=now() WHERE id=$1", [
    input.jobId,
  ])
  for (const item of input.uploaded) {
    const mediaKind = item.mediaKind || (String(item.image.mimeType || '').startsWith('video/') ? 'video' : 'image')
    const sizeBytes = item.sizeBytes ?? (item.image.data ? item.image.data.length : 0)
    const metadata = item.image.metadata || {}
    const asset = await client.query(
      'INSERT INTO assets(created_by,job_id,prompt,object_key,mime_type,width,height,size_bytes,checksum,media_kind,duration_seconds,fps,metadata) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13) RETURNING id',
      [
        input.createdBy,
        input.jobId,
        input.prompt,
        item.key,
        item.image.mimeType,
        item.image.width ?? null,
        item.image.height ?? null,
        sizeBytes,
        item.checksum,
        mediaKind,
        item.image.durationSeconds ?? null,
        item.image.fps ?? null,
        JSON.stringify(metadata),
      ],
    )
    await client.query('INSERT INTO generation_outputs(job_id,asset_id) VALUES($1,$2) ON CONFLICT DO NOTHING', [
      input.jobId,
      asset.rows[0].id,
    ])
  }
  await client.query(
    "UPDATE generation_jobs SET status='succeeded',phase='completed',progress=100,completed_at=now(),updated_at=now(),error_code=NULL,provider_error=NULL WHERE id=$1",
    [input.jobId],
  )
  await appendMediaJobCompleted(client, input.jobId)
  return true
}

export interface PersistJobFailureInput {
  jobId: string
  promptOptimizationId?: string | null
  phase: string
  code: string
  retryable: boolean
  providerError?: Record<string, unknown> | null
}

export async function persistJobFailure(
  client: pg.PoolClient,
  input: PersistJobFailureInput,
): Promise<boolean> {
  if (input.promptOptimizationId && input.phase !== 'generation_failed') {
    await client.query(
      "UPDATE prompt_optimizations SET status='failed',error_code=$2,completed_at=CASE WHEN $3 THEN NULL ELSE now() END,updated_at=now() WHERE id=$1",
      [input.promptOptimizationId, input.code, input.retryable],
    )
  }
  const updated = await client.query(
    `UPDATE generation_jobs SET status=$2,phase=$3,error_code=$4,provider_error=$5,provider_reference_id=COALESCE($6,provider_reference_id),completed_at=${input.retryable ? 'NULL' : 'now()'},updated_at=now() WHERE id=$1 AND status='running' RETURNING id`,
    [
      input.jobId,
      input.retryable ? 'retry_wait' : 'failed',
      input.phase,
      input.code,
      input.providerError,
      input.providerError?.providerReferenceId || null,
    ],
  )
  const changed = Boolean(updated.rowCount && updated.rowCount > 0)
  if (changed && !input.retryable) await appendMediaJobCompleted(client, input.jobId)
  return changed
}

/** The job transition and its next delivery must commit together. */
export async function persistPreRunFailure(input: PersistJobFailureInput, attempt: number, retryCycle: string): Promise<void> {
  if (!retryCycle) throw new Error('MISSING_RETRY_CYCLE')
  const retryable = input.retryable && Number.isSafeInteger(attempt) && attempt >= 1 && attempt < MAX_PRE_RUN_ATTEMPTS
  await transaction(async client => {
    const owner = await client.query(
      "SELECT id FROM generation_jobs WHERE id=$1 AND status='running' AND attempt=$2 AND started_at=$3::timestamptz FOR UPDATE",
      [input.jobId, attempt, retryCycle],
    )
    if (!owner.rows.length) throw new Error('JOB_STATE_CONFLICT')
    const changed = await persistJobFailure(client, { ...input, retryable })
    if (!changed) throw new Error('JOB_STATE_CONFLICT')
    if (retryable) {
      await client.query(
        'INSERT INTO outbox_events(event_type,aggregate_id,payload,dedupe_key) VALUES($1,$2,$3,$4) ON CONFLICT DO NOTHING',
        ['generation.retry', input.jobId, { jobId: input.jobId }, `generation.retry:${input.jobId}:${retryCycle}:${attempt}`],
      )
    }
  })
}

/** Only the failed claim's owner may restore a pre-run claim for redelivery. */
async function restorePreRunClaim(job: Record<string, unknown>): Promise<void> {
  await db().query(
    `UPDATE generation_jobs SET status='queued',attempt=attempt-1,updated_at=now()
     WHERE id=$1 AND status='running' AND attempt=$2 AND started_at=$3::timestamptz
       AND deleted_at IS NULL AND cancel_requested_at IS NULL
       AND NOT EXISTS (SELECT 1 FROM provider_runs WHERE job_id=$1
         AND (submitted_at >= $3::timestamptz OR operation_state IN ('submitting','submission_unknown','waiting','importing','canceling')))`,
    [job.id, job.attempt, job.retry_cycle],
  )
}

async function deleteUploadedObjects(uploaded: Array<{ key: string }>): Promise<void> {
  let storage: WorkerStorageDriver | null = null
  try {
    storage = await getStorageDriver()
  } catch {
    console.error('generated media cleanup skipped', { code: 'STORAGE_NOT_CONFIGURED' })
    return
  }
  for (const item of uploaded) {
    assertProviderLease()
    try {
      await storage.delete(item.key, providerLeaseSignal())
    } catch (error) {
      console.error('generated media cleanup failed', {
        key: item.key,
        code: error instanceof Error ? error.name : 'STORAGE_DELETE_FAILED',
      })
    }
  }
}

interface ResolvedSnapshot {
  revision: ModelConfigRevisionEntity
  config: ProviderConfig
}

async function resolveSnapshot(job: Record<string, unknown>): Promise<ResolvedSnapshot> {
  const modelId = String(job.model_id)
  let revision: ModelConfigRevisionEntity | null = null
  if (job.model_revision_id) {
    revision = await getModelConfigRevisionById(db(), String(job.model_revision_id))
  }
  if (!revision) {
    revision = await getLatestModelConfigRevision(db(), modelId)
  }
  if (!revision) throw new Error('INVALID_CONFIG')
  const credentialId = revision.credentialId || (job.provider_credential_id as string | undefined) || null
  // Fail closed: no ALLOW_PROVIDER_ENV_FALLBACK. A missing credential id or
  // row is PROVIDER_NOT_CONFIGURED; an undecryptable envelope is
  // INVALID_CREDENTIAL. The stored encryption_key_id selects the purpose key.
  if (!credentialId) throw new Error('PROVIDER_NOT_CONFIGURED')
  const row = await findProviderCredential(db(), credentialId)
  if (!row || !row.enabled || !hasStoredCredentialSecret(row)) throw new Error('PROVIDER_NOT_CONFIGURED')
  let rawCredential: string
  try {
    rawCredential = decryptStoredCredential(row)
  } catch {
    throw new Error('INVALID_CREDENTIAL')
  }
  const decoded = decodeStoredCredential(row, rawCredential, revision)
  const baseUrl = revision.baseUrl || (job.provider_base_url as string | undefined) || undefined
  const normalized = revision.normalizedConfig || {}
  // Provider timeout and output cap resolve from runtime settings (DB first,
  // legacy env second, contract defaults last), never direct env reads here.
  // normalize timeoutMs strictly: an explicitly invalid value fails
  // INVALID_CONFIG instead of silently widening the provider wait.
  const configuredTimeout = (normalized as Record<string, unknown>).timeoutMs
  let timeoutMs: number
  if (configuredTimeout === undefined || configuredTimeout === null || configuredTimeout === '') {
    timeoutMs = await resolveProviderTimeoutMs().catch(() => 300_000)
  } else {
    const parsed = Number(configuredTimeout)
    if (!Number.isSafeInteger(parsed) || parsed <= 0) throw new Error('INVALID_CONFIG')
    timeoutMs = parsed
  }
  const configuredMaxBytes = (normalized as Record<string, unknown>).maxBytes
  const maxBytes = resolveOutputMaxBytes(
    configuredMaxBytes ?? await resolveRuntimeMaxOutputBytes().catch(() => undefined),
  )
  const config: ProviderConfig = {
    baseUrl,
    credential: decoded,
    timeoutMs,
    maxBytes,
  }
  return { revision, config }
}

/** Placement roles both video plugins understand; coarser stored roles stay positional. */
const FORWARDABLE_INPUT_ROLES = ['first_frame', 'last_frame', 'reference_image', 'mask']

/**
 * Translate a queued job row into the normalized request a plugin receives.
 *
 * Exported for tests: this is the boundary where a declared parameter either
 * reaches the vendor or silently does not, and a slip here is invisible in every
 * other layer's output.
 */
export function buildMediaRequest(job: Record<string, unknown>, prompt: string, inputImages: MediaInputImage[] | undefined, revision: ModelConfigRevisionEntity): MediaRequest {
  const mediaKind = job.media_kind === 'video' ? 'video' : 'image'
  const normalized = (job.normalized_request as Record<string, unknown> | null) || null
  const params = (normalized?.parameters as Record<string, unknown> | undefined) || {}
  const vendorModelId = revision.vendorModelId || String(job.vendor_model_id || '')
  const count = Number(params.count ?? job.count ?? 1)
  const size = (params.size as string) || (job.size as string) || undefined
  const quality = (params.quality as string) || (job.quality as string) || undefined
  const watermark = Boolean(params.watermark ?? job.watermark ?? false)
  const durationSeconds = params.durationSeconds !== undefined ? Number(params.durationSeconds)
    : params.duration !== undefined ? Number(params.duration) : undefined
  const fps = params.fps !== undefined ? Number(params.fps) : undefined
  const extra: Record<string, unknown> = {}
  // TODO(media-params): remove this mirror once the two video adapters
  // (packages/providers/src/plugins/veo-video, .../seedance-video) read their
  // controls from `request.parameters` instead of `request.extra`.
  // Missing: that migration is a design change, not a rename. Each adapter owns a
  // per-control source chain (provider-native spellings, credential/config `extra`
  // fallbacks, grammar and range checks) and reads keys beyond these six
  // (`imageRoles`, `storageUri`, `personGeneration`, `negativePrompt`,
  // `enhancePrompt`, `resizeMode`, `compressionQuality`, ...); `parameters` only
  // carries the six post-validation controls, so the adapters cannot switch
  // without reworking those chains and their config-level overrides.
  // Impact until then: the loop is load-bearing — dropping a key makes a video
  // adapter silently submit its vendor default while `parameters` still holds the
  // intended value. media-request.test.ts fences the two bags against divergence.
  for (const key of ['aspectRatio', 'resolution', 'audio', 'duration', 'seed', 'fps']) {
    if (params[key] !== undefined) extra[key] = params[key]
  }
  if (size && mediaKind === 'video' && !extra.aspectRatio) extra.aspectRatio = size
  const storedRoles = inputImages?.map(image => image.role)
  // Only a complete list of placement roles is trustworthy: a partial list, an
  // untagged legacy row, or a role a plugin cannot place (prompt_image,
  // source_video) must keep today's positional behaviour instead of being
  // rejected upstream or misplacing frames.
  if (storedRoles && storedRoles.length > 0 && storedRoles.every(role => !!role && FORWARDABLE_INPUT_ROLES.includes(role))) {
    extra.imageRoles = storedRoles
  }
  return {
    modality: mediaKind,
    vendorModelId,
    prompt,
    size,
    quality,
    count: Number.isSafeInteger(count) && count > 0 ? count : 1,
    watermark,
    durationSeconds: durationSeconds !== undefined && Number.isFinite(durationSeconds) ? durationSeconds : undefined,
    fps: fps !== undefined && Number.isFinite(fps) ? fps : undefined,
    inputImages,
    // Every declared parameter the API already admitted. This is the *stored*
    // set rather than a re-filter against the pinned revision's descriptors, and
    // that is deliberate: `normalized_request` is post-validation, so filtering
    // again here would duplicate a decision already made — and dropping anything
    // a legacy pinned revision still carries would silently remove a size from
    // an in-flight job. Losing a parameter on the way to a vendor is a billable
    // mistake; forwarding one a plugin ignores is not.
    parameters: Object.keys(params).length > 0 ? { ...params } as MediaRequest['parameters'] : undefined,
    extra: Object.keys(extra).length > 0 ? extra : undefined,
  }
}

export function classifySubmitError(error: unknown, _pluginId: string): { code: string; retryable: boolean; diagnostic: Record<string, unknown> | null } {
  if (error instanceof NormalizedProviderError) {
    const code = error.message
    const retryable = code === 'PROVIDER_TEMPORARY_ERROR' || code === 'PROVIDER_TIMEOUT' || code === 'OUTPUT_READ_FAILED'
    return { code, retryable, diagnostic: { ...error.diagnostic } }
  }
  if (error instanceof LanguageModelHttpError) {
    const code = /^[A-Z0-9_]+$/.test(error.message) ? error.message : 'GENERATION_FAILED'
    const retryable = ['PROVIDER_TEMPORARY_ERROR', 'PROVIDER_TIMEOUT', 'PROVIDER_DOWNLOAD_FAILED', 'PROVIDER_BUSY'].includes(code)
    return { code, retryable, diagnostic: (error.diagnostic as unknown as Record<string, unknown>) || null }
  }
  const code = error instanceof Error && /^[A-Z0-9_]+$/.test(error.message) ? error.message : 'GENERATION_FAILED'
  const retryable = ['PROVIDER_TEMPORARY_ERROR', 'PROVIDER_TIMEOUT', 'PROVIDER_DOWNLOAD_FAILED', 'PROVIDER_BUSY', 'INPUT_IMAGE_UNAVAILABLE', 'STORAGE_TEMPORARY_ERROR', 'PROMPT_OPTIMIZATION_TEMPORARY_ERROR', 'LANGUAGE_MODEL_RESPONSE_INVALID'].includes(code)
  // An uploaded bundle cannot import NormalizedProviderError (zero runtime imports), so
  // it signals as `Object.assign(new Error('<CODE>'), { diagnostic })` and instanceof
  // never matches. Keep that diagnostic instead of collapsing it to null.
  const carried = error && typeof error === 'object' ? (error as { diagnostic?: unknown }).diagnostic : undefined
  if (carried && typeof carried === 'object' && !Array.isArray(carried)) {
    return { code, retryable, diagnostic: carried as Record<string, unknown> }
  }
  return { code, retryable, diagnostic: null }
}

/**
 * Synchronous plugins (image) resolve submit inline and expose no poll
 * entrypoint; async plugins (video) park runs in waiting/submission_unknown.
 */
export function isSynchronousPlugin(plugin: Pick<MediaProviderPlugin, 'poll'>): boolean {
  return typeof plugin?.poll !== 'function'
}

/**
 * Close and release the current run after a failed synchronous submit, set
 * the job to retry_wait, and enqueue a new outbox submission.
 *
 * Returns false ONLY when the retry budget is exhausted (plan.retry false);
 * the caller then fails the job terminal. Any transaction, CAS-conflict, or
 * persistence failure throws SyncRetryPersistenceError, which processJob's
 * outer catch rethrows untouched (never persisted as a terminal provider
 * failure) so the queue can leave the message unacknowledged for XAUTOCLAIM
 * redelivery.
 */
async function retrySyncSubmit(
  run: ProviderRunEntity,
  job: Record<string, unknown>,
  attempt: number,
  code: string,
  diagnostic: Record<string, unknown> | null,
): Promise<boolean> {
  const plan = planSyncSubmitRetry(attempt, code, diagnostic)
  if (!plan.retry || !plan.outboxEventType) return false
  const dedupeKey = `${plan.outboxEventType}:${run.id}`
  try {
    await transaction(async client => {
      const updatedRun = await updateProviderRunState(client, {
        runId: run.id,
        expectedStateRevision: run.stateRevision,
        operationState: plan.runOperationState,
        error: { code, message: code, retryable: true, details: diagnostic || undefined },
        releaseCapacity: plan.releaseCapacity,
        completed: plan.completeRun,
      })
      if (!updatedRun) throw new Error('RUN_STATE_CONFLICT')
      const jobTransitioned = await persistJobFailure(client, {
        jobId: String(job.id),
        promptOptimizationId: (job.prompt_optimization_id as string | null) || null,
        phase: 'generation_failed',
        code,
        retryable: true,
        providerError: diagnostic,
      })
      if (!jobTransitioned) throw new Error('JOB_STATE_CONFLICT')
      await client.query(
        'INSERT INTO outbox_events(event_type,aggregate_id,payload,dedupe_key) VALUES($1,$2,$3,$4) ON CONFLICT DO NOTHING',
        [plan.outboxEventType, job.id, { jobId: job.id }, dedupeKey],
      )
    })
  } catch (error) {
    throw new SyncRetryPersistenceError(error)
  }
  return true
}

async function failRunTerminal(run: ProviderRunEntity, job: Record<string, unknown>, code: string, diagnostic: Record<string, unknown> | null, phase: string): Promise<void> {
  await transaction(async client => {
    await updateProviderRunState(client, {
      runId: run.id,
      expectedStateRevision: run.stateRevision,
      operationState: 'failed',
      error: { code, message: code, retryable: false, details: diagnostic || undefined },
      releaseCapacity: true,
      completed: true,
      nextActionAt: null,
    })
    await persistJobFailure(client, {
      jobId: String(job.id),
      promptOptimizationId: (job.prompt_optimization_id as string | null) || null,
      phase,
      code,
      retryable: false,
      providerError: diagnostic,
    })
  })
}

async function persistCanceledRun(client: pg.PoolClient, run: ProviderRunEntity, job: Record<string, unknown>, terminalState: 'canceled' | 'succeeded'): Promise<void> {
  await updateProviderRunState(client, {
    runId: run.id,
    expectedStateRevision: run.stateRevision,
    operationState: terminalState,
    releaseCapacity: true,
    completed: true,
    nextActionAt: null,
  })
  await client.query("UPDATE generation_jobs SET status='canceled',phase='completed',completed_at=now(),updated_at=now() WHERE id=$1 AND status IN ('queued','running','retry_wait')", [job.id])
  await appendMediaJobCompleted(client, String(job.id))
}

async function cancelJobWithRun(run: ProviderRunEntity, job: Record<string, unknown>, terminalState: 'canceled' | 'succeeded' = 'canceled'): Promise<void> {
  await transaction(client => persistCanceledRun(client, run, job, terminalState))
}

async function storeRunWaiting(run: ProviderRunEntity, result: OperationResult): Promise<ProviderRunEntity | null> {
  return updateProviderRunState(db(), {
    runId: run.id,
    expectedStateRevision: run.stateRevision,
    operationState: 'waiting',
    remoteId: result.remoteId ?? null,
    nextActionAt: nextActionAtForRetryAfter(result.retryAfterMs),
    encryptedStatePayload: encryptOpaqueState(result.opaqueState),
    encryptedStateKeyId: result.opaqueState ? PROVIDER_RUN_STATE_KEY_ID : null,
    outputManifest: (stripOutputManifest(result.outputs) as unknown as Record<string, unknown> | null) || null,
    providerAccepted: Boolean(result.remoteId),
  })
}

async function storeRunUnknown(run: ProviderRunEntity, result: OperationResult): Promise<ProviderRunEntity | null> {
  return updateProviderRunState(db(), {
    runId: run.id,
    expectedStateRevision: run.stateRevision,
    operationState: 'submission_unknown',
    remoteId: result.remoteId ?? null,
    nextActionAt: result.retryAfterMs ? nextActionAtForRetryAfter(result.retryAfterMs) : submissionUnknownNextActionAt(),
    encryptedStatePayload: encryptOpaqueState(result.opaqueState),
    encryptedStateKeyId: result.opaqueState ? PROVIDER_RUN_STATE_KEY_ID : null,
    outputManifest: (stripOutputManifest(result.outputs) as unknown as Record<string, unknown> | null) || null,
  })
}

async function uploadBufferToS3(key: string, data: Buffer, contentType: string): Promise<string | null> {
  return putStorageObjectLarge(key, data, contentType, providerLeaseSignal())
}

async function importRunOutputs(run: ProviderRunEntity, job: Record<string, unknown>, revision: ModelConfigRevisionEntity, config: ProviderConfig, outputs: OutputDescriptor[], prompt: string): Promise<void> {
  const requestedCount = Number(job.count ?? 1)
  if (!Number.isSafeInteger(requestedCount) || requestedCount < 1 || outputs.length !== requestedCount) {
    await failRunTerminal(
      run,
      job,
      'PROVIDER_IMAGE_COUNT_MISMATCH',
      { requestedCount, receivedCount: outputs.length },
      'generation_failed',
    )
    return
  }
  const mediaKind = job.media_kind === 'video' ? 'video' : 'image'
  const createdBy = String(job.created_by)
  const plugin = resolveMediaPlugin(revision.pluginId, revision.pluginVersion)
  const context = fenceProviderContext(createMediaExecutionContext(revision.pluginId, revision.pluginVersion, { config }))
  const manifest = stripOutputManifest(outputs)
  await updateProviderRunState(db(), {
    runId: run.id,
    expectedStateRevision: run.stateRevision,
    operationState: 'importing',
    outputManifest: (manifest as unknown as Record<string, unknown> | null) || null,
    nextActionAt: null,
  }).then(updated => { run = updated })
  const persistedKeys: string[] = []
  const uploaded: PersistJobSuccessInput['uploaded'] = []
  // Preview bytes are produced while the source buffer is still in hand, but
  // uploaded and attached only after the persist transaction closes, so sharp /
  // ffmpeg CPU time never holds `FOR UPDATE` locks.
  const derivedPreviews = new Map<string, DerivedPreview>()
  try {
    for (const descriptor of outputs) {
      assertProviderLease()
      const existing = await getOutputIngestionByRunIndex(db(), run.id, descriptor.index).catch(() => null)
      if (existing && (existing as unknown as Record<string, unknown>).ingestionState === 'persisted' && (existing as unknown as Record<string, unknown>).assetId) {
        continue
      }
      const storageKey = ingestionStorageKey(createdBy, run.id, descriptor.index, descriptor.mimeType)
      const ingestion = await registerOutputIngestion(db(), {
        jobId: String(job.id),
        runId: run.id,
        outputIndex: descriptor.index,
        mediaKind,
        storageObjectKey: storageKey,
        metadata: { mimeType: descriptor.mimeType },
      })
      const ingestionId = (ingestion as unknown as Record<string, unknown>).id as string
      await updateOutputIngestion(db(), { id: ingestionId, ingestionState: 'downloading', downloadStarted: true }).catch(() => null)
      let bounded
      try {
        bounded = plugin.openOutput
          ? await plugin.openOutput(descriptor, config, context)
          : await context.readOutput(descriptor, { maxBytes: config.maxBytes, timeoutMs: config.timeoutMs })
      } catch (error) {
        if (error instanceof ProviderLeaseLostError) throw error
        assertProviderLease()
        await updateOutputIngestion(db(), { id: ingestionId, ingestionState: 'failed', error: { code: 'PROVIDER_DOWNLOAD_FAILED', message: 'PROVIDER_DOWNLOAD_FAILED' } }).catch(() => null)
        throw new Error('PROVIDER_DOWNLOAD_FAILED', { cause: error })
      }
      assertProviderLease()
      const checksum = createHash('sha256').update(bounded.data).digest('hex')
      await updateOutputIngestion(db(), { id: ingestionId, ingestionState: 'uploading', checksum, sizeBytes: bounded.data.length, mimeType: bounded.mimeType }).catch(() => null)
      let multipartId: string | null = null
      try {
        assertProviderLease()
        multipartId = await uploadBufferToS3(storageKey, bounded.data, bounded.mimeType)
      } catch (error) {
        if (error instanceof ProviderLeaseLostError) throw error
        assertProviderLease()
        await updateOutputIngestion(db(), { id: ingestionId, ingestionState: 'failed', error: { code: 'STORAGE_TEMPORARY_ERROR', message: 'STORAGE_TEMPORARY_ERROR' } }).catch(() => null)
        throw new Error('STORAGE_TEMPORARY_ERROR', { cause: error })
      }
      assertProviderLease()
      persistedKeys.push(storageKey)
      await updateOutputIngestion(db(), { id: ingestionId, ingestionState: 'verifying', multipartUploadId: multipartId, downloadCompleted: true }).catch(() => null)
      // Gallery preview, best effort: a preview is an optimisation, so nothing
      // in here may change the outcome of a successful generation.
      try {
        const derived = await buildDerivedPreview(bounded.data, storageKey, bounded.mimeType, mediaKind)
        if (derived.state === 'ready') derivedPreviews.set(storageKey, derived.preview)
        else console.warn('asset_preview_skipped', { runId: run.id, storageKey, reason: derived.reason })
      } catch (error) {
        console.error('asset_preview_failed', { runId: run.id, storageKey, message: String(error) })
      }
      uploaded.push({
        key: storageKey,
        image: {
          mimeType: bounded.mimeType,
          width: bounded.width ?? descriptor.width ?? null,
          height: bounded.height ?? descriptor.height ?? null,
          durationSeconds: descriptor.durationSeconds ?? (bounded.metadata?.durationSeconds as number | undefined) ?? null,
          fps: (bounded.metadata?.fps as number | undefined) ?? null,
          metadata: { ...(descriptor.metadata || {}), ...(bounded.metadata || {}) },
        },
        checksum,
        mediaKind,
        sizeBytes: bounded.data.length,
      })
      assertProviderLease()
      await updateOutputIngestion(db(), { id: ingestionId, ingestionState: 'persisted', attached: true }).catch(() => null)
    }
    assertProviderLease()
    const latest = await getProviderRunById(db(), run.id)
    const revisionNow = latest ? latest.stateRevision : run.stateRevision
    const persisted = await transaction(async client => {
      assertProviderLease()
      const ok = await persistJobSuccess(client, { jobId: String(job.id), createdBy, prompt, uploaded })
      if (!ok) {
        const current = await client.query('SELECT status,deleted_at,cancel_requested_at FROM generation_jobs WHERE id=$1 FOR UPDATE', [job.id])
        if (current.rows[0]?.status === 'canceled' || current.rows[0]?.deleted_at || isCancelRequested(current.rows[0] || {})) {
          await persistCanceledRun(client, { ...run, stateRevision: revisionNow }, job, 'succeeded')
        } else {
          throw new LifecyclePersistenceError(new Error('JOB_STATE_CONFLICT'))
        }
        return false
      }
      for (const item of uploaded) {
        const assetRow = await client.query('SELECT id FROM assets WHERE job_id=$1 AND object_key=$2', [job.id, item.key])
        const assetId = assetRow.rows[0]?.id as string | undefined
        if (assetId) {
          const ingestions = await client.query('SELECT id FROM output_ingestions WHERE run_id=$1 AND storage_object_key=$2', [run.id, item.key])
          for (const row of ingestions.rows) {
            await client.query('UPDATE output_ingestions SET asset_id=$1,ingestion_state=$2,attached_at=now(),updated_at=now() WHERE id=$3', [assetId, 'persisted', row.id])
          }
        }
      }
      await updateProviderRunState(client, {
        runId: run.id,
        expectedStateRevision: revisionNow,
        operationState: 'succeeded',
        releaseCapacity: true,
        completed: true,
        nextActionAt: null,
      })
      return true
    })
    if (persisted) {
      await attachDerivedPreviews(String(job.id), mediaKind, uploaded.map(item => item.key), derivedPreviews)
    } else {
      await deleteUploadedObjects(persistedKeys.map(key => ({ key })))
    }
  } catch (error) {
    // Deterministic run/index keys can be reused by a replacement owner. A
    // fenced or uncertain owner must never delete objects it may now be using.
    if (!(error instanceof ProviderLeaseLostError)) {
      assertProviderLease()
      await deleteUploadedObjects(persistedKeys.map(key => ({ key })))
    }
    throw error
  }
}

/**
 * Upload the previews produced in `importRunOutputs` and point the asset rows at
 * them, outside the persist transaction.
 *
 * Runs after the transaction on purpose: `assets` rows exist by then, and the
 * (possibly seconds-long) ffmpeg spawn for a video poster never runs while
 * row locks are held. Every failure path here is terminal for the preview only
 * — the job already succeeded, so the worst outcome is a gallery tile that
 * falls back to the original object.
 */
async function attachDerivedPreviews(
  jobId: string,
  mediaKind: 'image' | 'video',
  storageKeys: string[],
  derivedPreviews: Map<string, DerivedPreview>,
): Promise<void> {
  for (const key of storageKeys) {
    let assetId: string | undefined
    try {
      const assetRow = await db().query('SELECT id FROM assets WHERE job_id=$1 AND object_key=$2', [jobId, key])
      assetId = assetRow.rows[0]?.id as string | undefined
      if (!assetId) continue
      const preview = derivedPreviews.get(key)
      if (!preview) {
        // Skipped or failed above: record the attempt so a re-runnable backfill
        // selects ('none','failed') and still terminates.
        await db().query("UPDATE assets SET thumbnail_state='failed',updated_at=now() WHERE id=$1", [assetId])
        continue
      }
      await uploadBufferToS3(preview.objectKey, preview.bytes, preview.mimeType)
      // A video poster IS the preview: one object, both columns, which also
      // finally gives the long-dormant `poster_object_key` a writer and the API
      // a real `posterUrl`.
      await db().query(
        `UPDATE assets SET thumbnail_object_key=$2,thumbnail_mime_type=$3,thumbnail_width=$4,thumbnail_height=$5,thumbnail_state='ready',poster_object_key=CASE WHEN $6::boolean THEN $2 ELSE poster_object_key END,updated_at=now() WHERE id=$1`,
        [
          assetId,
          preview.objectKey,
          preview.mimeType,
          preview.width > 0 ? preview.width : null,
          preview.height > 0 ? preview.height : null,
          mediaKind === 'video',
        ],
      )
    } catch (error) {
      console.error('asset_preview_attach_failed', { jobId, objectKey: key, assetId, message: String(error) })
      if (assetId) {
        await db().query("UPDATE assets SET thumbnail_state='failed',updated_at=now() WHERE id=$1", [assetId]).catch(() => null)
      }
    }
  }
}

async function handleTerminalResult(run: ProviderRunEntity, job: Record<string, unknown>, revision: ModelConfigRevisionEntity, config: ProviderConfig, result: OperationResult, prompt: string): Promise<void> {
  if (result.status === 'succeeded') {
    const freshJob = await db().query('SELECT status,deleted_at,cancel_requested_at FROM generation_jobs WHERE id=$1', [job.id])
    if (!freshJob.rows[0] || freshJob.rows[0].status === 'canceled' || freshJob.rows[0].deleted_at || isCancelRequested(freshJob.rows[0])) {
      await cancelJobWithRun(run, job, 'succeeded')
      return
    }
  }
  if (result.status === 'succeeded' && result.outputs && result.outputs.length > 0) {
    await importRunOutputs(run, job, revision, config, result.outputs, prompt)
    return
  }
  if (result.status === 'canceled') {
    const latest = await getProviderRunById(db(), run.id)
    await cancelJobWithRun(latest || run, job)
    return
  }
  const detail = result.error ? `${result.error.code}: ${result.error.detail}` : 'PROVIDER_EMPTY_RESULT'
  const code = result.error ? result.error.code : 'PROVIDER_EMPTY_RESULT'
  console.error('provider terminal failure', redactForLog({ pluginId: revision.pluginId, code }) as Record<string, unknown>)
  const latest = await getProviderRunById(db(), run.id)
  await failRunTerminal(latest || run, job, code, result.error ? { ...result.error, detail } as unknown as Record<string, unknown> : { detail } as Record<string, unknown>, 'generation_failed')
}

/** Poll a single provider run under a Postgres lease. Exported for maintenance/dispatch. */
export async function pollProviderRun(runId: string): Promise<boolean> {
  const handled = await withProviderLease(runId, async leased => {
    let run: ProviderRunEntity = leased
    // A soft-deleted job is still the owner of a remote provider task. Filtering
    // it out here would answer JOB_NOT_FOUND before the cancel branch and leave
    // a billable task running at the provider after the user deleted the job.
    const jobRes = await db().query('SELECT * FROM generation_jobs WHERE id=$1', [run.jobId])
    const job = jobRes.rows[0] as Record<string, unknown> | undefined
    if (!job) {
      await updateProviderRunState(db(), { runId: run.id, expectedStateRevision: run.stateRevision, operationState: 'failed', error: { code: 'JOB_NOT_FOUND', message: 'JOB_NOT_FOUND' }, releaseCapacity: true, completed: true })
      return true
    }
    if (!isNonTerminalRunState(run.operationState)) return true
    // Deletion is a cancellation intent, exactly like cancel_requested_at.
    if (job.deleted_at || job.status === 'canceled' || isCancelRequested(job)) {
      await requestRemoteCancel(run, job)
      return true
    }
    const { revision, config } = await resolveSnapshot(job)
    const opaque = decryptOpaqueState(run.encryptedStatePayload, run.encryptedStateKeyId)
    const plugin = resolveMediaPlugin(revision.pluginId, revision.pluginVersion)
    const context = fenceProviderContext(createMediaExecutionContext(revision.pluginId, revision.pluginVersion, { config }))
    if (!run.remoteId) {
      if (isSynchronousPlugin(plugin)) {
        const recoveryCode = syncNoRemotePollCode(run.operationState)
        await failRunTerminal(
          run,
          job,
          recoveryCode,
          recoveryCode === 'PROVIDER_TEMPORARY_ERROR'
            ? { detail: 'SYNC_SUBMIT_RECOVERY_WITHOUT_REMOTE_ID' }
            : { detail: 'SYNC_PLUGIN_MISSING_REMOTE_ID' },
          'generation_failed',
        )
        return true
      }
      await reconcileUnknownSubmission(run, config.timeoutMs || 300_000, {
        expire: () => failRunTerminal(run, job, 'PROVIDER_TIMEOUT', { detail: 'SUBMISSION_UNKNOWN_DEADLINE_EXCEEDED' }, 'generation_failed'),
        wait: async () => { await updateProviderRunState(db(), { runId: run.id, expectedStateRevision: run.stateRevision, operationState: 'submission_unknown', nextActionAt: submissionUnknownNextActionAt() }) },
      })
      return true
    }
    let result: OperationResult
    try {
      if (!plugin.poll) {
        await failRunTerminal(run, job, 'PROVIDER_EMPTY_RESULT', { detail: 'SYNC_PLUGIN_UNEXPECTED_POLL' }, 'generation_failed')
        return true
      } else {
        assertProviderLease()
        result = await plugin.poll(run.remoteId, opaque, config, context)
      }
    } catch (error) {
      if (error instanceof ProviderLeaseLostError) throw error
      assertProviderLease()
      const classified = classifySubmitError(error, revision.pluginId)
      if (classified.retryable) {
        await updateProviderRunState(db(), { runId: run.id, expectedStateRevision: run.stateRevision, nextActionAt: nextActionAtForRetryAfter(undefined) })
        return true
      }
      await failRunTerminal(run, job, classified.code, classified.diagnostic, 'generation_failed')
      return true
    }
    assertProviderLease()
    const fresh = await getProviderRunById(db(), run.id)
    if (!fresh) return true
    run = fresh
    if (result.status === 'waiting' || result.status === 'submission_unknown') {
      const target = result.status === 'submission_unknown' ? 'submission_unknown' : 'waiting'
      await updateProviderRunState(db(), {
        runId: run.id,
        expectedStateRevision: run.stateRevision,
        operationState: target,
        remoteId: result.remoteId ?? run.remoteId,
        nextActionAt: nextActionAtForRetryAfter(result.retryAfterMs),
        encryptedStatePayload: result.opaqueState ? encryptOpaqueState(result.opaqueState) : undefined,
        encryptedStateKeyId: result.opaqueState ? PROVIDER_RUN_STATE_KEY_ID : undefined,
        outputManifest: result.outputs ? (stripOutputManifest(result.outputs) as unknown as Record<string, unknown> | null) : undefined,
        providerAccepted: Boolean(result.remoteId),
      })
      await db().query("UPDATE generation_jobs SET phase=$2,progress=COALESCE(progress,0),updated_at=now() WHERE id=$1 AND status='running'", [job.id, target === 'waiting' ? 'provider_waiting' : 'provider_submitting']).catch(() => {})
      return true
    }
    const promptRow = await db().query('SELECT prompt FROM generation_jobs WHERE id=$1', [job.id])
    await handleTerminalResult(run, job, revision, config, result, String(promptRow.rows[0]?.prompt || job.prompt || ''))
    return true
  })
  if (handled === undefined) throw new ProviderLeaseLostError()
  return handled
}

async function requestRemoteCancel(run: ProviderRunEntity, job: Record<string, unknown>): Promise<void> {
  try {
    await reconcileRemoteCancel(run, job)
  } catch (error) {
    if (error instanceof ProviderLeaseLostError) throw error
    throw new LifecyclePersistenceError(error)
  }
}

async function reconcileRemoteCancel(run: ProviderRunEntity, job: Record<string, unknown>): Promise<void> {
  if (!isNonTerminalRunState(run.operationState)) return
  // Schedule before resolving credentials or doing network I/O, so a crash or
  // unavailable provider cannot strand a canceling run with no next action.
  run = await updateProviderRunState(db(), { runId: run.id, expectedStateRevision: run.stateRevision, operationState: 'canceling', nextActionAt: nextActionAtForRetryAfter(undefined) })
  await db().query("UPDATE generation_jobs SET phase='provider_canceling',updated_at=now() WHERE id=$1", [job.id])
  let snapshot: ResolvedSnapshot | undefined
  await reconcileCancellation({
    assertLease: assertProviderLease,
    isLeaseLost: error => error instanceof ProviderLeaseLostError,
    invoke: async () => {
      snapshot = await resolveSnapshot(job)
      const { revision, config } = snapshot
      const plugin = resolveMediaPlugin(revision.pluginId, revision.pluginVersion)
      const context = fenceProviderContext(createMediaExecutionContext(revision.pluginId, revision.pluginVersion, { config }))
      const opaque = decryptOpaqueState(run.encryptedStatePayload, run.encryptedStateKeyId)
      if (!run.remoteId) return undefined
      // Providers without cancellation can still confirm completion via poll.
      return plugin.cancel ? plugin.cancel(run.remoteId, opaque, config, context)
        : plugin.poll?.(run.remoteId, opaque, config, context)
    },
    pending: async result => {
      // The job (or its credential/model) may have been deleted after the run
      // started. Without a snapshot the provider call cannot be attempted again,
      // so record an explicit unconfirmed cancel instead of re-arming forever.
      if (!snapshot) {
        await updateProviderRunState(db(), {
          runId: run.id, expectedStateRevision: run.stateRevision, operationState: 'failed',
          error: { code: 'CANCEL_UNCONFIRMED', message: 'CANCEL_UNCONFIRMED', retryable: false },
          releaseCapacity: true, completed: true,
        })
        return
      }
      if (!run.remoteId && unknownSubmissionExpired(run, snapshot.config.timeoutMs || 300_000)) {
        await failRunTerminal(run, job, 'PROVIDER_TIMEOUT', { detail: 'SUBMISSION_UNKNOWN_DEADLINE_EXCEEDED' }, 'generation_failed')
        return
      }
      await updateProviderRunState(db(), {
        runId: run.id, expectedStateRevision: run.stateRevision,
        operationState: 'canceling', nextActionAt: nextActionAtForRetryAfter(result?.retryAfterMs),
        remoteId: result?.remoteId ?? run.remoteId,
        encryptedStatePayload: result?.opaqueState ? encryptOpaqueState(result.opaqueState) : undefined,
        encryptedStateKeyId: result?.opaqueState ? PROVIDER_RUN_STATE_KEY_ID : undefined,
      })
    },
    // A completion racing cancellation is terminal remotely, but the user has
    // canceled locally: discard outputs rather than importing into a canceled job.
    terminal: result => result.status === 'succeeded'
      ? cancelJobWithRun(run, job, 'succeeded')
      : handleTerminalResult(run, job, snapshot!.revision, snapshot!.config, result, String(job.prompt || '')),
  })
}

/**
 * Capacity wait requeue. The caller owns the transaction: the transition and its
 * delivery must commit or roll back together. `attempt` is decremented because a
 * claim increments it before capacity is known, and queueing must not spend the
 * pre-run retry budget.
 */
export async function requeueCapacityWait(client: Pick<pg.PoolClient, 'query'>, jobId: string, retryCycle: string, attempt: number): Promise<boolean> {
  const requeued = await client.query(
    `UPDATE generation_jobs SET status='queued',attempt=GREATEST(attempt-1,0),updated_at=now()
     WHERE id=$1 AND status='running' AND started_at=$2::timestamptz AND attempt=$3
       AND deleted_at IS NULL AND cancel_requested_at IS NULL
     RETURNING updated_at::text AS requeue_cycle`,
    [jobId, retryCycle, attempt],
  )
  const cycle = (requeued.rows[0] as { requeue_cycle: string } | undefined)?.requeue_cycle
  // A cancelled or re-owned job needs no delivery from this attempt.
  if (!cycle) return false
  await client.query(
    `INSERT INTO outbox_events(event_type,aggregate_id,payload,dedupe_key)
     VALUES('generation.retry',$1,$2::jsonb,$3) ON CONFLICT (dedupe_key) WHERE dedupe_key IS NOT NULL DO NOTHING`,
    [jobId, JSON.stringify({ jobId }), `generation.retry:capacity:${jobId}:${cycle}`],
  )
  return true
}

export async function processJob(jobId: string, runId?: string): Promise<boolean> {
  if (runId) {
    await pollProviderRun(runId)
    return true
  }
  const claimed = await transaction(async client => {
    const r = await client.query('SELECT * FROM generation_jobs WHERE id=$1 AND deleted_at IS NULL FOR UPDATE', [jobId])
    const job = r.rows[0] as Record<string, unknown> | undefined
    if (!job) return null
    const claimDecision = decideJobClaim(job)
    if (claimDecision === 'ignore') return null
    if (claimDecision === 'cancel') {
      await client.query("UPDATE generation_jobs SET status='canceled',phase='completed',completed_at=now(),updated_at=now() WHERE id=$1", [job.id])
      await appendMediaJobCompleted(client, String(job.id))
      return { ...(job as object), status: 'canceled', canceledAtClaim: true } as unknown as Record<string, unknown>
    }
    await client.query("UPDATE generation_jobs SET status='running',started_at=COALESCE(started_at,now()),updated_at=now(),attempt=attempt+1,phase=COALESCE(phase,'preprocessing') WHERE id=$1", [job.id])
    // Keep PostgreSQL precision; JS Date truncates the cycle/ownership timestamp.
    const updated = await client.query('SELECT *,started_at::text AS retry_cycle FROM generation_jobs WHERE id=$1', [job.id])
    return updated.rows[0] as Record<string, unknown>
  })
  if (!claimed) {
    const latest = await getLatestProviderRunForJob(db(), jobId)
    if (latest && isNonTerminalRunState(latest.operationState)) {
      await pollProviderRun(latest.id)
    } else {
      const current = await db().query('SELECT * FROM generation_jobs WHERE id=$1 AND deleted_at IS NULL', [jobId])
      // This may be a reclaimed copy of the active owner's stream message.
      // Do not ACK its only delivery, and never infer ownership from running.
      if (current.rows[0]?.status === 'running') throw new LifecyclePersistenceError(new Error('PRE_RUN_OWNERSHIP_UNAVAILABLE'))
    }
    return true
  }
  if ((claimed as Record<string, unknown>).canceledAtClaim) return true
  let providerRequestStarted = false
  let providerRunStarted = false
  try {
    const prompt = await preprocessPrompt(claimed as PreprocessPromptJob)
    const currentRes = await db().query('SELECT * FROM generation_jobs WHERE id=$1 AND deleted_at IS NULL', [claimed.id])
    const current = currentRes.rows[0] as Record<string, unknown> | undefined
    if (decideClaimedJob(current) === 'cancel') {
      const latest = await getLatestProviderRunForJob(db(), String(claimed.id)).catch(() => null)
      if (latest && isNonTerminalRunState(latest.operationState)) {
        const canceled = await withProviderLease(latest.id, async leased => {
          await requestRemoteCancel(leased, current || claimed)
          return true
        })
        if (canceled === undefined) throw new ProviderLeaseLostError()
      } else if (current) {
        try {
          await transaction(async client => {
            await client.query("UPDATE generation_jobs SET status='canceled',phase='completed',completed_at=now(),updated_at=now() WHERE id=$1 AND status IN ('queued','running','retry_wait')", [claimed.id])
            await appendMediaJobCompleted(client, String(claimed.id))
          })
        } catch (error) {
          throw new LifecyclePersistenceError(error)
        }
      }
      return true
    }
    const existingRun = await getLatestProviderRunForJob(db(), String(claimed.id))
    if (existingRun && isNonTerminalRunState(existingRun.operationState)) {
      try { await pollProviderRun(existingRun.id) } catch (error) { throw new LifecyclePersistenceError(error) }
      return true
    }
    // generation_jobs.attempt is the retry budget of *this* cycle: manual retry
    // resets it to 0, pre-run failures decrement it, and the sync-submit plan
    // compares it against MAX_SYNC_SUBMIT_ATTEMPTS. provider_runs is
    // UNIQUE(job_id, attempt) across every cycle, so reusing that number makes
    // the retry's first submission collide with the previous cycle's run.
    // Submission numbering therefore continues above every run the job already
    // has, while the budget keeps counting from the cycle's own attempt.
    const cycleAttempt = Number(claimed.attempt || 1)
    const runAttempt = existingRun && Number.isSafeInteger(existingRun.attempt)
      ? Math.max(cycleAttempt, existingRun.attempt + 1)
      : cycleAttempt
    const { revision, config } = await resolveSnapshot((current || claimed) as Record<string, unknown>)
    const jobRow = (current || claimed) as Record<string, unknown>
    const clientToken = `${String(jobRow.id)}:${String(claimed.retry_cycle)}:a${cycleAttempt}:${String(revision.id).slice(0, 8)}`
    const idempotent = await transaction(async client => {
      // Snapshot reads above can outlive a short cancellation or a pre-run
      // reaper. Guard this claim on the same row lock before creating a run.
      const owner = await client.query(
        `SELECT id FROM generation_jobs WHERE id=$1 AND status='running' AND attempt=$2 AND started_at=$3::timestamptz
          AND cancel_requested_at IS NULL AND deleted_at IS NULL FOR UPDATE`,
        [jobRow.id, cycleAttempt, claimed.retry_cycle],
      )
      if (!owner.rows.length) return null
      return acquireModelCapacity(client, {
        modelId: String(jobRow.model_id),
        providerId: revision.providerId,
        pluginId: revision.pluginId,
        clientToken,
        jobId: String(jobRow.id),
        attempt: runAttempt,
      })
    })
    if (!idempotent) return true
    if (!idempotent.acquired) {
      const capacityDecision = decideCapacityDenial(idempotent.reason)
      if (capacityDecision === 'terminal_invalid_config') {
        await transaction(async client => {
          await persistJobFailure(client, { jobId: String(jobRow.id), promptOptimizationId: (jobRow.prompt_optimization_id as string) || null, phase: 'generation_failed', code: 'INVALID_CONFIG', retryable: false, providerError: null })
        })
        return true
      }
      // Waiting for capacity is not a provider attempt: requeue and delivery
      // commit together (a swallowed outbox failure would strand the job in
      // queued with no reaper), and the claim's attempt increment is undone so
      // queueing can never consume the pre-run retry budget.
      await transaction(client => requeueCapacityWait(client, String(jobRow.id), String(claimed.retry_cycle), cycleAttempt))
      return true
    }
    providerRunStarted = true
    const submitted = await withProviderLease((idempotent.run as ProviderRunEntity).id, async run => {
      // Capacity acquisition can return an existing run. A replacement poller
      // may also have advanced it before this lease was acquired: never submit
      // a waiting, uncertain, or already terminal run again.
      if (run.operationState !== 'submitting' || run.remoteId) return true
      await db().query("UPDATE generation_jobs SET phase='provider_submitting',provider_id=$2,plugin_id=$3,plugin_version=$4,updated_at=now() WHERE id=$1", [jobRow.id, revision.providerId, revision.pluginId, revision.pluginVersion]).catch(() => {})
      const inputImages = await resolveMediaInputImages(String(jobRow.id)).catch(error => {
        const code = error instanceof Error && /^[A-Z0-9_]+$/.test(error.message) ? error.message : 'INVALID_INPUT_IMAGE'
        throw new Error(code)
      })
      const request: MediaRequest = buildMediaRequest(jobRow, prompt, inputImages, revision)
      const plugin = resolveMediaPlugin(revision.pluginId, revision.pluginVersion)
      const context = fenceProviderContext(createMediaExecutionContext(revision.pluginId, revision.pluginVersion, { config }))
      let result: OperationResult
      try {
        try { await plugin.validateRequest(request, config) } catch (error) {
          const code = error instanceof Error && /^[A-Z0-9_]+$/.test(error.message) ? error.message : 'INVALID_REQUEST'
          throw new Error(code)
        }
        // Input loading and provider validation may have taken appreciable
        // time. A cancel observed here must not start a paid provider call.
        try {
          const fresh = await db().query('SELECT status,deleted_at,cancel_requested_at FROM generation_jobs WHERE id=$1', [jobRow.id])
          const row = fresh.rows[0] as Record<string, unknown> | undefined
          if (!row || row.deleted_at || decideClaimedJob(row) === 'cancel' || row.status !== 'running') {
            await cancelJobWithRun(run, jobRow)
            return true
          }
        } catch (error) {
          if (error instanceof ProviderLeaseLostError) throw error
          throw new LifecyclePersistenceError(error)
        }
        assertProviderLease()
        providerRequestStarted = true
        result = await plugin.submit(request, config, context)
      } catch (error) {
        if (error instanceof ProviderLeaseLostError || error instanceof LifecyclePersistenceError) throw error
        assertProviderLease()
        if (error instanceof Error && /^(INVALID_REQUEST|INVALID_CONFIG|INVALID_CREDENTIAL|PROVIDER_REJECTED)$/.test(error.message)) {
          await failRunTerminal(run, jobRow, error.message, null, 'generation_failed')
          return true
        }
        const classified = classifySubmitError(error, revision.pluginId)
        if (isSynchronousPlugin(plugin)) {
          if (!planSyncSubmitRetry(cycleAttempt, classified.code, classified.diagnostic).retry) {
            await failRunTerminal(run, jobRow, classified.code, classified.diagnostic, 'generation_failed')
            return true
          }
          await retrySyncSubmit(run, jobRow, cycleAttempt, classified.code, classified.diagnostic)
          return true
        }
        if (classified.retryable) {
          await updateProviderRunState(db(), { runId: run.id, expectedStateRevision: run.stateRevision, operationState: 'submission_unknown', nextActionAt: submissionUnknownNextActionAt(), error: { code: classified.code, message: classified.code, retryable: true } })
          await db().query("UPDATE generation_jobs SET status='running',phase='provider_submitting',updated_at=now() WHERE id=$1", [jobRow.id]).catch(() => {})
          return true
        }
        await failRunTerminal(run, jobRow, classified.code, classified.diagnostic, classified.code.startsWith('PROMPT_') || classified.code.startsWith('LANGUAGE_') ? 'optimization_failed' : 'generation_failed')
        return true
      }
      assertProviderLease()
      if (result.status === 'failed' && isSynchronousPlugin(plugin) && isSyncRetryableResultError(result)) {
        const retryError = (result.error || null) as unknown as Record<string, unknown> | null
        const retryCode = result.error?.code || 'PROVIDER_TEMPORARY_ERROR'
        if (planSyncSubmitRetry(cycleAttempt, retryCode, retryError).retry) {
          await retrySyncSubmit(run, jobRow, cycleAttempt, retryCode, retryError)
          return true
        }
      }
      const resultDisposition = decideSubmitResult(result, isSynchronousPlugin(plugin))
      if (resultDisposition === 'waiting' || resultDisposition === 'submission_unknown' || resultDisposition === 'empty_sync_remote') {
        if (resultDisposition === 'empty_sync_remote') {
          await failRunTerminal(run, jobRow, 'PROVIDER_EMPTY_RESULT', { detail: 'SYNC_PLUGIN_MISSING_REMOTE_ID' }, 'generation_failed')
          return true
        }
        if (resultDisposition === 'waiting') {
          await storeRunWaiting(run, result)
          await db().query("UPDATE generation_jobs SET phase='provider_waiting',updated_at=now() WHERE id=$1", [jobRow.id]).catch(() => {})
          return true
        }
        await storeRunUnknown(run, result)
        await db().query("UPDATE generation_jobs SET phase='provider_submitting',updated_at=now() WHERE id=$1", [jobRow.id]).catch(() => {})
        return true
      }
      if (resultDisposition === 'submitting') {
        await updateProviderRunState(db(), { runId: run.id, expectedStateRevision: run.stateRevision, operationState: 'waiting', remoteId: result.remoteId ?? null, nextActionAt: nextActionAtForRetryAfter(result.retryAfterMs), encryptedStatePayload: encryptOpaqueState(result.opaqueState), encryptedStateKeyId: result.opaqueState ? PROVIDER_RUN_STATE_KEY_ID : null, providerAccepted: Boolean(result.remoteId) })
        return true
      }
      await handleTerminalResult(run, jobRow, revision, config, result, prompt)
      return true
    })
    if (submitted === undefined) throw new ProviderLeaseLostError()
    return submitted
  } catch (error) {
    if (isSyncRetryPersistenceError(error) || error instanceof LifecyclePersistenceError || error instanceof ProviderLeaseLostError) throw error
    // Once submit was invoked, an unhandled error is a local persistence/import
    // failure, not evidence of provider rejection. Leave uncertainty reserved.
    if (providerRequestStarted) throw new LifecyclePersistenceError(error)
    const code = error instanceof Error && /^[A-Z0-9_]+$/.test(error.message) ? error.message : 'GENERATION_FAILED'
    const temporary = ['PROVIDER_TEMPORARY_ERROR', 'PROVIDER_TIMEOUT', 'PROVIDER_DOWNLOAD_FAILED', 'PROVIDER_BUSY', 'INPUT_IMAGE_UNAVAILABLE', 'STORAGE_TEMPORARY_ERROR', 'PROMPT_OPTIMIZATION_TEMPORARY_ERROR', 'LANGUAGE_MODEL_RESPONSE_INVALID', 'PROMPT_TEMPLATE_SELECTION_INVALID', 'PROMPT_OUTPUT_INVALID'].includes(code)
    const phase = code.startsWith('PROMPT_TEMPLATE') ? 'template_failed' : code.startsWith('PROMPT_') || code.startsWith('LANGUAGE_') ? 'optimization_failed' : 'generation_failed'
    const providerError = error instanceof LanguageModelHttpError ? error.diagnostic as unknown as Record<string, unknown> : null
    let latest: ProviderRunEntity | null
    try {
      latest = await getLatestProviderRunForJob(db(), String(claimed.id))
    } catch (persistenceError) {
      if (!providerRunStarted) {
        try { await restorePreRunClaim(claimed) } catch (restoreError) {
          throw new LifecyclePersistenceError(new AggregateError([persistenceError, restoreError]))
        }
      }
      throw new LifecyclePersistenceError(persistenceError)
    }
    if (!providerRunStarted && (!latest || shouldCreateNewRun(latest.operationState))) {
      try {
        await persistPreRunFailure({
          jobId: String(claimed.id), promptOptimizationId: (claimed.prompt_optimization_id as string) || null,
          phase, code, retryable: temporary, providerError,
        }, Number(claimed.attempt), String(claimed.retry_cycle || ''))
      } catch (persistenceError) {
        try { await restorePreRunClaim(claimed) } catch (restoreError) {
          throw new LifecyclePersistenceError(new AggregateError([persistenceError, restoreError]))
        }
        throw new LifecyclePersistenceError(persistenceError)
      }
      return true
    }
    const persistFailure = async (leased?: ProviderRunEntity) => transaction(async client => {
      if (leased) {
        await updateProviderRunState(client, { runId: leased.id, expectedStateRevision: leased.stateRevision,
          nextActionAt: temporary ? nextActionAtForRetryAfter(undefined) : null,
          ...(temporary ? {} : { operationState: 'failed', releaseCapacity: true, completed: true }),
        })
        // Recovery polls an existing run; no new submission is safe here.
        if (temporary) return true
      }
      await persistJobFailure(client, {
        jobId: String((claimed as Record<string, unknown>).id),
        promptOptimizationId: ((claimed as Record<string, unknown>).prompt_optimization_id as string) || null,
        phase,
        code,
        retryable: temporary,
        providerError,
      })
      return true
    })
    // This catch runs after the submission lease was released. Reacquire before
    // recovery writes; another owner or terminal run must never be overwritten.
    if (latest) {
      if (shouldCreateNewRun(latest.operationState)) return true
      if (await withProviderLease(latest.id, leased => persistFailure(leased)) === undefined) throw new ProviderLeaseLostError()
    } else await persistFailure()
    return true
  }
}
