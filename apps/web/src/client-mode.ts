// Display preference only; never use this to authorize privileged operations.
export function isNativeShell(search: string): boolean {
  return search === '?client=native'
}
