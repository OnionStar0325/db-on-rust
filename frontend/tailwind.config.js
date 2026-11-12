/** @type {import('tailwindcss').Config} */
export default {
  content: [
    "./index.html",
    "./src/**/*.{js,ts,jsx,tsx}",
  ],
  theme: {
    extend: {
      colors: {
        jb: {
          bg: '#1e1f22',          // 메인 에디터/캔버스 배경 (JetBrains New UI Dark)
          panel: '#2b2d30',       // 사이드바/툴바/패널 배경
          header: '#2b2d30',      // 상단 헤더
          active: '#1e1f22',      // 활성 탭 배경
          hover: '#35373c',       // 호버 상태
          border: '#393b40',      // 경계선
          borderLight: '#4e5157', // 포커스 경계선
          accent: '#336fe6',      // JetBrains Blue (white text 4.61:1)
          success: '#57965c',     // JetBrains Green (Run 버튼)
          warn: '#f78a2e',        // Warning Amber
          error: '#f75464',       // Error Red
          text: '#dfe1e5',        // 기본 텍스트
          muted: '#9ba0a8',       // 부가 텍스트 (panel 5.25:1, hover 4.53:1)
          icon: '#aeb3c0',        // 아이콘 기본색
        }
      },
      fontFamily: {
        mono: ['"JetBrains Mono"', 'Consolas', 'Menlo', 'monospace'],
        sans: ['-apple-system', 'BlinkMacSystemFont', '"Segoe UI"', 'Roboto', 'sans-serif'],
      }
    },
  },
  plugins: [],
}
