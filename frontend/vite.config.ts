import { readFileSync } from 'node:fs';
import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';

/** 앱 버전: Cargo.toml 의 [workspace.package] version (릴리스 태그와 같은 값). 못 읽으면 package.json 버전 */
const appVersion = (() => {
  try {
    const toml = readFileSync(new URL('../Cargo.toml', import.meta.url), 'utf8');
    const section = toml.split(/^\[workspace\.package\]\s*$/m)[1]?.split(/^\[/m)[0] ?? '';
    const m = section.match(/^version\s*=\s*"([^"]+)"/m);
    if (m) return m[1];
  } catch {
    // Cargo.toml 이 없는 위치에서 빌드
  }
  return JSON.parse(readFileSync(new URL('./package.json', import.meta.url), 'utf8')).version as string;
})();

export default defineConfig({
  plugins: [react()],
  define: {
    __APP_VERSION__: JSON.stringify(appVersion),
  },
  server: {
    port: 3000,
    proxy: {
      '/api': {
        target: 'http://127.0.0.1:8080',
        changeOrigin: true,
        // 통합 터미널 (/api/terminal/ws)
        ws: true,
      },
    },
  },
});
