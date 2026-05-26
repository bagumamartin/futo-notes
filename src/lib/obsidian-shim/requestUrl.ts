// `requestUrl` is Obsidian's CORS-bypassing HTTP helper. v1 uses native fetch,
// adequate for the top-25's network needs (most call origins that send CORS
// headers). If a real plugin lands that needs raw CORS bypass, route through
// a FUTO-owned helper in src/lib/ (not from here — this dir is lint-banned
// from @tauri-apps imports).

export interface RequestUrlParam {
  url: string;
  method?: string;
  headers?: Record<string, string>;
  body?: string | ArrayBuffer;
  contentType?: string;
  throw?: boolean;
}

export interface RequestUrlResponse {
  status: number;
  headers: Record<string, string>;
  arrayBuffer: ArrayBuffer;
  json: unknown;
  text: string;
}

async function doRequest(param: RequestUrlParam | string): Promise<RequestUrlResponse> {
  const opts: RequestUrlParam = typeof param === 'string' ? { url: param } : param;
  const headers = { ...opts.headers };
  if (opts.contentType && !headers['Content-Type']) headers['Content-Type'] = opts.contentType;
  const res = await fetch(opts.url, {
    method: opts.method ?? 'GET',
    headers,
    body: opts.body,
  });
  const buf = await res.arrayBuffer();
  const text = new TextDecoder().decode(buf);
  let json: unknown;
  try { json = JSON.parse(text); } catch { json = undefined; }
  const hdrs: Record<string, string> = {};
  res.headers.forEach((v, k) => { hdrs[k] = v; });
  const response: RequestUrlResponse = { status: res.status, headers: hdrs, arrayBuffer: buf, text, json };
  if (opts.throw !== false && res.status >= 400) {
    throw new Error(`requestUrl ${opts.url} failed: ${res.status}`);
  }
  return response;
}

export const requestUrl = doRequest;
