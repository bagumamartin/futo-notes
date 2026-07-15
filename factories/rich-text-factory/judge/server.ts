export function viteCommandArgs(port: number): string[] {
  return ['exec', 'vite', '--host', '127.0.0.1', '--port', String(port), '--strictPort'];
}
