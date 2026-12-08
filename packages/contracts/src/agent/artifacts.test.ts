import assert from 'node:assert/strict'
import test from 'node:test'
import { API_ENDPOINTS } from '../endpoints'
import { AGENT_SANDBOX_FILE_MAX_BYTES, isAgentSandboxFileContent, isAgentSandboxMarkdownFilename } from './artifacts'

test('Agent artifact endpoint helpers preserve the session-scoped REST paths', () => {
  const sessionId = '12345678-1234-1234-1234-123456789abc'
  const artifactId = 'text:23456789-2345-2345-2345-23456789abcd'
  const threadId = '3456789a-3456-3456-3456-3456789abcde'
  const artifactsPath = `/api/agent/sessions/${sessionId}/artifacts`
  const artifactPath = `${artifactsPath}/text%3A23456789-2345-2345-2345-23456789abcd`
  assert.equal(API_ENDPOINTS.agent.artifacts(sessionId), artifactsPath)
  assert.equal(API_ENDPOINTS.agent.artifact(sessionId, artifactId), artifactPath)
  assert.equal(API_ENDPOINTS.agent.artifactThreads(sessionId, artifactId), `${artifactPath}/threads`)
  assert.equal(API_ENDPOINTS.agent.artifactThread(sessionId, artifactId, threadId), `${artifactPath}/threads/${threadId}`)
  assert.equal(API_ENDPOINTS.agent.artifactThreadReplies(sessionId, artifactId, threadId), `${artifactPath}/threads/${threadId}/replies`)
})

test('Agent artifact endpoint helpers URI-encode every dynamic segment independently', () => {
  const sessionId = 'session/one ?#%'
  const artifactId = 'media:asset/二?%'
  const threadId = 'thread/reply #&%'
  const artifactsPath = '/api/agent/sessions/session%2Fone%20%3F%23%25/artifacts'
  const artifactPath = `${artifactsPath}/media%3Aasset%2F%E4%BA%8C%3F%25`
  const threadPath = `${artifactPath}/threads/thread%2Freply%20%23%26%25`
  assert.equal(API_ENDPOINTS.agent.artifacts(sessionId), artifactsPath)
  assert.equal(API_ENDPOINTS.agent.artifact(sessionId, artifactId), artifactPath)
  assert.equal(API_ENDPOINTS.agent.artifactThreads(sessionId, artifactId), `${artifactPath}/threads`)
  assert.equal(API_ENDPOINTS.agent.artifactThread(sessionId, artifactId, threadId), threadPath)
  assert.equal(API_ENDPOINTS.agent.artifactThreadReplies(sessionId, artifactId, threadId), `${threadPath}/replies`)
})

test('sandbox artifacts only use a safe Markdown basename', () => {
  for (const filename of ['a.md', 'release-notes_1.md', 'x'.repeat(80) + '.md']) assert.ok(isAgentSandboxMarkdownFilename(filename), filename)
  for (const filename of ['.md', '-bad.md', '../a.md', 'sub/a.md', 'a\\b.md', 'script.html', 'a.md\n', 'a.md\0', 'x'.repeat(81) + '.md']) {
    assert.equal(isAgentSandboxMarkdownFilename(filename), false, filename)
  }
})

test('sandbox artifact content is valid, nonblank UTF-8 and byte bounded', () => {
  assert.ok(isAgentSandboxFileContent('# 标题 😀\r\n\tline\n'))
  assert.ok(isAgentSandboxFileContent('你'.repeat(AGENT_SANDBOX_FILE_MAX_BYTES / 3)))
  assert.equal(isAgentSandboxFileContent('你'.repeat(AGENT_SANDBOX_FILE_MAX_BYTES / 3) + '\n'), false)
  for (const content of [' ', '', '\uD800', '\uDC00', 'hello\0', 'bell\x07', 'escape\x1b', 'delete\x7f', null, []]) assert.equal(isAgentSandboxFileContent(content), false)
})
