//! 터널 왕복 시간 측정 결과. 엔진이 재고, 상태 화면과 트레이가 보여 준다.

use crate::i18n::{L10n, Lang};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Latency {
    /// 아직 재지 않았거나 연결 중이 아니다.
    #[default]
    Pending,
    Ms(u32),
    /// 응답이 제한 시간 안에 오지 않았다. 측정은 계속한다.
    Timeout,
    /// 서버가 측정용 연결을 거부해 이번 연결에서는 재지 않는다.
    Unavailable,
}

impl Latency {
    /// 화면에 보일 값. 보일 것이 없으면 `None`이다.
    pub fn label(self, lang: Lang) -> Option<String> {
        match self {
            Latency::Ms(ms) => Some(format!("{ms}ms")),
            Latency::Timeout => Some(L10n::new("응답 없음", "No response").get(lang).to_string()),
            Latency::Pending | Latency::Unavailable => None,
        }
    }

    pub fn ms(self) -> Option<u32> {
        match self {
            Latency::Ms(ms) => Some(ms),
            _ => None,
        }
    }

    /// 프런트엔드로 넘기는 상태 이름.
    pub fn name(self) -> &'static str {
        match self {
            Latency::Pending => "pending",
            Latency::Ms(_) => "ok",
            Latency::Timeout => "timeout",
            Latency::Unavailable => "unavailable",
        }
    }
}
