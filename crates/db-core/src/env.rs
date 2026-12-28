use serde::{Deserialize, Serialize};

/// 운영 환경 분류
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EnvironmentLevel {
    Production,
    Staging,
    Development,
    Local,
    Custom(String),
}

/// 환경별 테마 및 색상 설정
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvironmentTheme {
    pub level: EnvironmentLevel,
    /// 메인 뱃지 및 테두리 색상 (Hex 코드, 예: #E53935)
    pub primary_color: String,
    /// 배경 하이라이트 투명도 색상
    pub background_tint: String,
    /// 텍스트 색상
    pub text_color: String,
    /// 안전 경고 플래그 (Production 등에서 위험 쿼리 방지)
    pub require_confirmation_for_dml: bool,
}

impl EnvironmentTheme {
    /// 기본 환경별 프리셋 생성
    pub fn preset(level: EnvironmentLevel) -> Self {
        match level {
            EnvironmentLevel::Production => Self {
                level,
                primary_color: "#E53935".to_string(),      // Red
                background_tint: "rgba(229, 57, 53, 0.08)".to_string(),
                text_color: "#FFFFFF".to_string(),
                require_confirmation_for_dml: true,
            },
            EnvironmentLevel::Staging => Self {
                level,
                primary_color: "#FB8C00".to_string(),      // Amber/Orange
                background_tint: "rgba(251, 140, 0, 0.06)".to_string(),
                text_color: "#FFFFFF".to_string(),
                require_confirmation_for_dml: false,
            },
            EnvironmentLevel::Development => Self {
                level,
                primary_color: "#43A047".to_string(),      // Green
                background_tint: "rgba(67, 160, 71, 0.05)".to_string(),
                text_color: "#FFFFFF".to_string(),
                require_confirmation_for_dml: false,
            },
            EnvironmentLevel::Local => Self {
                level,
                primary_color: "#1E88E5".to_string(),      // Blue
                background_tint: "rgba(30, 136, 229, 0.04)".to_string(),
                text_color: "#FFFFFF".to_string(),
                require_confirmation_for_dml: false,
            },
            EnvironmentLevel::Custom(name) => Self {
                level: EnvironmentLevel::Custom(name),
                primary_color: "#8E24AA".to_string(),      // Purple
                background_tint: "rgba(142, 36, 170, 0.05)".to_string(),
                text_color: "#FFFFFF".to_string(),
                require_confirmation_for_dml: false,
            },
        }
    }
}

/// 데이터베이스 접속 프로필
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectionProfile {
    pub id: String,
    pub name: String,
    pub environment: EnvironmentTheme,
    pub connection_url: String,
    pub read_only: bool,
    /// 스키마 오브젝트를 캐싱할 대상 스키마(복수 가능). 비어 있으면 드라이버가 알려 주는 전체(자동).
    #[serde(default)]
    pub cache_schemas: Vec<String>,
    /// 저장된 비밀번호를 OS 자격 증명 저장소에서 찾지 못해 비밀번호 없이 불러온 접속 (런타임 표시)
    #[serde(default)]
    pub secret_missing: bool,
    /// 소속 그룹 이름 (None = 미분류). 그룹의 순서는 서버가 따로 관리한다.
    #[serde(default)]
    pub group: Option<String>,
    /// 공용 캐시 이름 (None = 이 접속 전용 로컬 캐시). 같은 이름을 지정한 접속끼리 하나의 캐시 영역을 쓰고,
    /// 그 안에서 스키마 이름이 같은 캐시 정보를 함께 참조한다.
    #[serde(default)]
    pub shared_cache: Option<String>,
    /// 커넥션 풀 최대 연결 수 (None = 기본 5)
    #[serde(default)]
    pub pool_max: Option<u32>,
    /// 유휴 연결을 닫기까지의 시간(초) (None = 기본 600)
    #[serde(default)]
    pub pool_idle_secs: Option<u64>,
    /// 기본 트랜잭션 모드: true 면 수동 커밋(Manual), false 면 자동 커밋(Auto-Commit)
    #[serde(default)]
    pub manual_commit: bool,
    /// SQL Server: SELECT 의 테이블에 `WITH (NOLOCK)` 이 없으면 에디터에 경고를 표시한다
    #[serde(default)]
    pub warn_nolock: bool,
    /// 비밀번호(SQLite 는 암호화 키)를 OS 자격 증명 저장소에 저장할지. false 면 접속할 때 입력받아
    /// 앱이 켜져 있는 동안 메모리에만 둔다 (저장 파일·자격 증명 저장소에 남기지 않음). 예전 파일에는 없으므로 기본 true
    #[serde(default = "default_true")]
    pub save_password: bool,
    /// (런타임 표시) 비밀번호를 저장하지 않는 접속인데 이번 실행에서 아직 입력받지 않았다: 접속 전에 입력 창을 띄운다
    #[serde(default)]
    pub login_required: bool,
    /// (런타임 표시) 저장된 비밀번호(키)가 있다: 접속 편집 창에서 계정 확인 뒤 볼 수 있다
    #[serde(default)]
    pub has_password: bool,
}

fn default_true() -> bool {
    true
}
