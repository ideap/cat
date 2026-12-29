export interface ApiResponse<T> {
  code: number
  message: string
  data: T
}

export async function apiGet<T>(url: string): Promise<T> {
  const response = await fetch(url)
  const body = (await response.json()) as ApiResponse<T>
  if (body.code !== 0) {
    throw new Error(body.message || 'request failed')
  }
  return body.data
}

async function send<T>(method: string, url: string, payload: unknown): Promise<T> {
  const response = await fetch(url, {
    method,
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(payload)
  })
  const body = (await response.json()) as ApiResponse<T>
  if (body.code !== 0) {
    throw new Error(body.message || 'request failed')
  }
  return body.data
}

export function apiPut<T>(url: string, payload: unknown): Promise<T> {
  return send<T>('PUT', url, payload)
}

export function apiPost<T>(url: string, payload: unknown): Promise<T> {
  return send<T>('POST', url, payload)
}

export function query(path: string, params: Record<string, string | undefined>): string {
  const search = new URLSearchParams()
  for (const [key, value] of Object.entries(params)) {
    if (value !== undefined && value !== '') {
      search.set(key, value)
    }
  }
  const text = search.toString()
  return text ? `${path}?${text}` : path
}

export function errorText(e: unknown): string {
  return e instanceof Error ? e.message : String(e)
}

export function fixed(value: unknown, digits = 2): string {
  if (value === null || value === undefined) {
    return '-'
  }
  return Number(Number(value).toFixed(digits)).toString()
}

export function percent(value: unknown): string {
  return `${fixed(value)}%`
}
