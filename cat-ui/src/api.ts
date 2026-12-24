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

export async function apiPut<T>(url: string, payload: unknown): Promise<T> {
  const response = await fetch(url, {
    method: 'PUT',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(payload)
  })
  const body = (await response.json()) as ApiResponse<T>
  if (body.code !== 0) {
    throw new Error(body.message || 'request failed')
  }
  return body.data
}

export function hourQuery(period: string): string {
  return period ? `period=${encodeURIComponent(period)}` : ''
}
