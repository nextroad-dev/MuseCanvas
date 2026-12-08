// VM suites replace imports and transpile without a production source map.
// A unique non-file URL keeps useful stack traces without attributing synthetic
// CommonJS offsets to the original TS/TSX file in V8 coverage.
export function virtualSource(source) {
  return { filename: `musecanvas-test-vm://compiled/${encodeURIComponent(String(source))}` }
}
