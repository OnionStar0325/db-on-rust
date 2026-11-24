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
          // 기본 키(PK) 컬럼 표시 (그리드 헤더, 사이드바 컬럼 트리) — DESIGN.md color.key
          key: '#fbbf24',
          // 결과 그리드 변경 상태 — DESIGN.md color.grid.* (배경은 불투명도를 붙여 쓴다: deleted/added 30%, edited 40%)
          grid: {
            deleted: '#f87171',       // 삭제 예정 행 글자
            'deleted-bg': '#450a0a',  // 삭제 예정 행 배경
            'added-bg': '#022c22',    // 추가 행 배경
            edited: '#fcd34d',        // 수정한 셀 글자, 적용 대기 SQL
            'edited-bg': '#451a03',   // 수정한 셀 배경
          },
          // SQL 에디터/JSON View 구문 색상 (DataGrip 기본 Dark, DESIGN.md color.syntax.*)
          syntax: {
            text: '#BCBEC4',      // 기본 텍스트, 구두점
            key: '#C77DBB',       // 컬럼명 / JSON 노드명
            string: '#6AAB73',    // 문자열 값
            number: '#2AACB8',    // 숫자 값
            keyword: '#CF8E6D',   // 키워드 / JSON true·false·null
            variable: '#D5B778',  // 바인딩 변수 :name / $name / $1 (DESIGN.md color.syntax.variable)
          },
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
