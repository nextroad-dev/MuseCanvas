import { createServer } from 'node:http'

const port = Number(process.env.MUSE_E2E_SINK_PORT || 4311)
const calls = []
const sink = createServer((request, response) => {
  response.setHeader('Cache-Control', 'no-store')
  response.setHeader('Content-Type', 'application/json')
  if (request.url === '/__muse_e2e_health') return response.end('{"ready":true}')
  if (request.url === '/__muse_e2e_calls') return response.end(JSON.stringify(calls))
  calls.push({ method: request.method, path: request.url })
  response.statusCode = 503
  return response.end('{"error":"Mock browser tests may not call the API"}')
})
sink.listen(port, '127.0.0.1')
